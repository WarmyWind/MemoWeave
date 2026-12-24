# STO-005 一致加密快照与迁移恢复边界

`Storage::create_snapshot`仅供OPS/LIF调用，目标为Root拥有的快照目录。新建随机UUID的`.partial`，在独立只读SQLCipher连接中开启读事务，第一次读取`sto_commit_state.memory_seq`固定WAL视图；同时读取迁移owner/version/checksum。增量Backup API从同一事务复制到已设置原数据库密钥的独立目标。原单写连接继续处理事务，不为整个备份持有写锁。

每128页检查Root传入的非阻塞权限/删除水位守卫，120秒复制期限。完成后核对提交水位、`quick_check`、页HMAC与外键，目标完成WAL检查点并切换DELETE日志，再关闭、刷盘、流式计算密文SHA256。通过同目录硬链接原子发布新文件，不能覆盖已有文件；再次刷盘和复核守卫后才返回收据。失败无成功收据，尽力删除本次UUID文件。崩溃遗留的partial或无清单DB不能自动作为可恢复备份；其清单/保留管理由LIF负责。

收据包含稳定快照ID、绝对内部位置、提交水位、各模块迁移校验、密文字节/hash与耗时。不会包含密钥。`verify_snapshot`在Windows固定只读文件句柄、拒绝并发替换/写入，同时独立核对文件hash、SQLCipher完整性、外键、提交水位和迁移清单。已发布快照不可直接作为活动数据库打开；恢复先复制到隔离路径，LIF合并当前删除水位、复核授权并决定是否可启用。这个接口不备份blob、不移植DPAPI、不生成跨机恢复密钥、不恢复采集许可。

一次启动的待应用迁移在同一个 SQLCipher 事务中提交。已应用版本的校验值保持固定。旧程序遇到未知版本时拒绝打开。如果后续迁移失败，本次迁移的 DDL、数据变更和版本登记全部回滚，旧构建仍可核对原内容和提交水位。回归样本覆盖 180 天的编写数据。

真实故障验证分别使用SQLite隔离数据库`max_page_count`触发实际`SQLITE_FULL`、独立临时目录的256个命名空间阻塞触发真实文件写入错误、实际删除一份密文blob触发NotFound。没有填满宿主磁盘、改变全局权限或删除用户文件。ING消费者已有实际缺blob→`FileMissing`回归。`set_test_page_limit`仅`fault-injection`构建可用，发行构建必须禁用该feature。

Windows首次实测发现只读文件句柄不能执行`FlushFileBuffers`，返回AccessDenied；改用仅对新建快照文件打开的写句柄刷盘后重测通过。不能把这次失败算为成功备份。负例还覆盖复制中撤权、伪造提交/迁移元数据、错误密钥，以及重新计算外层hash后的内部密文损坏。

实现依据：[SQLite Online Backup API](https://sqlite.org/backup.html)、[SQLCipher API及cipher_integrity_check](https://www.zetetic.net/sqlcipher/sqlcipher-api/)（2026-11-14核对）。实际使用锁定的rusqlite0.38/SQLCipher4.10，而非仅据SQLite通用文档推定加密成功。
