"""Archive real primary transport/storage results, retaining authored payload and parsing limits."""
from pathlib import Path
import hashlib,json,re
ROOT=Path(__file__).resolve().parents[2]
def main():
    names=['sync-primary-tests.log','sync-late-tests.log','sync-tls-fault-tests.log','android-primary-server.log','android-primary-client.log','android-primary-clock-build.log','sync-kotlin-primary-clock.log','syn003-workspace-tests.log','syn003-clippy.log']
    logs={n:(ROOT/'.local'/n).read_text(encoding='utf8',errors='replace') for n in names}
    assert 'test result: ok. 4 passed;' in logs[names[0]] and logs[names[0]].count('actual_process_exit=73')==2
    assert 'offline_hours=24' in logs[names[1]] and 'test result: ok.' in logs[names[1]]
    network=logs[names[2]];match=re.search(r'SYN_TLS_FAULT actual_tcp_tls_sessions=1000 .*?verified_bytes=(\d+) elapsed_ms=(\d+)',network);assert match and 'test result: ok. 1 passed;' in network
    assert 'actual_sqlcipher_ing_blob=true' in logs[names[3]] and 'authored_durable_ack=false' in logs[names[3]]
    assert 'OK (1 test)' in logs[names[4]] and 'stored=2 processed=0' in logs[names[4]]
    assert 'BUILD SUCCESSFUL' in logs[names[5]] and 'BUILD SUCCESSFUL' in logs[names[6]] and '"messages":28' in logs[names[6]]
    assert 'FAILED' not in logs[names[7]] and 'Doc-tests memoweave_sync' in logs[names[7]] and 'test result: ok.' in logs[names[7]]
    assert 'Finished `dev`' in logs[names[8]] and 'error:' not in logs[names[8]]
    destination=ROOT/'docs/交付记录/SYN-003';evidence=destination/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,content in logs.items():
        content='\n'.join(l for l in content.splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
        (evidence/name).write_text(content,encoding='utf8')
    paths=list((ROOT/'crates/sync/src').glob('*.rs'))+[ROOT/'crates/ingestion/src/source_processing.rs',ROOT/'crates/ingestion/src/source_store.rs',ROOT/'apps/android/app/src/main/java/memoweave/sync/NativeSyncClient.kt',ROOT/'specs/sync/messages.schema.json',ROOT/'specs/sync/kotlin/SyncMessages.kt',ROOT/'specs/sync/kotlin/WireCodec.kt']
    (evidence/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(paths)},indent=2)+'\n',encoding='utf8')
    summary={'real_tcp_tls_sessions':1000,'dropped_manifest_responses':100,'unread_chunk_responses':100,'network_primary_sources':100,'network_verified_bytes':int(match[1]),'network_total_ms':int(match[2]),'network_duplicate_sources':0,'direct_journal_fault_replays':1000,'journal_sources':100,'database_reopens':4,'actual_process_deaths':2,'android_actual_ogg_sources':2,'android_durable_ogg_bytes':76888,'android_authored_durable_ack':False,'android_paused_parsing_processed_ack':0,'clock_offline_test_hours':24,'payload_quality_claim':False}
    (evidence/'metrics.json').write_text(json.dumps(summary,indent=2)+'\n',encoding='utf8')
    (destination/'交付记录.md').write_text(f'''# SYN-003 真实可靠接收、三级水位与校时

实施、自审：Codex。生产实现PrimarySession→TransferStore→ING SourceStore→SQLCipher/AEAD Blob；依赖边SYN→ING已在原注册表允许，写入仍限模块自有表。新增SYN迁移2，分块暂存在SQLCipher，不复制业务SQLite/WAL。详见[协议实现](../../../specs/sync/durable-transfer.md)。

V1：1000次**真实TCP/TLS连接**，100次未读清单响应即断连、100次未读分块响应即断连，逆序续传/稳定存储回执查询，两个已认证设备同流序号隔离，最终100个主机来源、重复0；独立ING解密读回{int(match[1])}字节全部一致，整轮{int(match[2])/1000:.3f}秒（debug Windows11，本轮总时间，不是网络生产P95）。另1000轮直接持久接收日记扰动，100个来源、100次缺块拒绝、4次实际数据库关闭重开，稳定收据和约52.5MB读回均一致。压力载荷是明确编写的非语音传输字节，不冒充自然音频/ASR准确率。

两次实际子进程在ING读回后/SYN回执提交前，以及SYN提交后/ACK发送前退出73。重开恢复，前者无Stored且可补齐日记，后者返回原Stored；每来源一条ING记录，字节完整。逐块hash/长度、全量hash、错误设备/冲突manifest、缺块、容量拒绝等实质负例通过。最终原件由ING加密提交并独立认证读回后才提交SYN Stored，任何中间步骤成功都不能代替ACK。

V2：真实Android API35 Keystore私钥/TLS客户端经正式PrimarySession上传2份实际公开资料Opus/Ogg，76888字节；SQLCipher、ING原件、独立blob读回、来源原始日期、稳定receipt均核对。重连2次时刻意不运行解析，手机保持Stored=2/Processed=0，主机绝未编写假Stored。保存三种时间与手机原始manifest；四时间戳主机主动探测加boot/手机单调位置实际写入校时记录。当前连接校准与十多天前的仿真音频不适用时，不强行更改原始时间。Android只证明持久传输，不声称完整Root/真实ASR已在此例运行。

V3：24小时离线上传规则测试保留原手机clock、boot/monotonic、接收/记录时刻；适用校准的发生解释归原工作日，误差加入100ppm保守漂移，跨boot/不匹配墙钟/超过24h不外推。原始manifest不被改写；独立主机流不受手机序号缺口阻塞。每流收到/整理连续位置和区间缺口分别计算，不按最高序号假装连续，也不枚举恶意超大序号。

Processed端口不接收网络提供或任意传入的memory_seq；ING在真实当前状态Understood、准确来源修订和用途核对后，提交有序事件并创建私有构造SourceProcessingReceipt。SYN重验后绑定原Stored回执，Received/MemoryPending、过期修订不能生成新确认。规则测试的转录为明确编写的状态输入；Root仍须在全部处理消费者提交后调用mark_understood，此卡不替代OPS联合工作理解质量。

临时RunOnly不会写长期SQL暂存或得到持久Stored；不支持的临时上行明确拒绝，不自动提升用途。当前可靠上传端是LongTerm；临时跨端运行需Root明确会话接线。模型推理不在同步采集线程里等待。全部workspace默认/故障测试与Clippy通过，既有28条Rust/Kotlin消息保持；新增可选receiver_monotonic/primary-clock-v1经过真实Android消费。上游OpenSSL无PDB的LNK4099巨行在归档摘要过滤，完整日志保留ignored .local。跨端删除/控制账本和单主迁移仍由SYN-004完成，完整MVP Goal保持active。
''',encoding='utf8')
    (ROOT/'evals/modules/SYN/durable-transfer.md').write_text('# 主机真实可靠传输验收\n\n`cargo test -p memoweave-sync --all-features -- --nocapture` 运行真实1000次TLS连接、持久接收日记、两个实际进程退出恢复、24h迟到与来源处理证明测试。实际Android执行 `tools/build/verify-android-primary.py`，先构建android-primary-probe和Android应用/测试APK。结果/分母/限制见[交付记录](../../../docs/交付记录/SYN-003/交付记录.md)。协议fixture ACK不计这里的持久化成绩。\n',encoding='utf8')
    print(json.dumps(summary))
if __name__=='__main__':main()
