# AND-004 模拟器长时运行（实施中）

用户明确先做Android模拟器MVP。两台API35不同设备轮廓（Pixel6、Pixel4）同时运行8小时真实墙钟：AudioRecord+麦克风前台服务、本地Silero与有界缓存；宿主麦克风关闭，实际硬件输入为模拟器输入，不能视为自然录音质量。

每5分钟，独立且明确标识的公开PCM模拟来源经过生产AudioPipeline的本地VAD/Opus/Keystore缓存；它不替代AudioRecord流，不将公开语音说成现场讲话。每分钟记录真实采样数、心跳、PSS、编码队列、保存数/字节、Doze和屏幕状态。90–120分钟断网，180–210分钟请求Doze；只有实际进入后的状态才计Doze证据。录音源未就绪时测试失败，不用重启掩盖中断。

`tools/build/android-endurance-matrix.py` 固定两份APK SHA及run UUID，启动实际instrumentation；进度/最终成功标志均在ignored `.local/android-8h-matrix/`。运行中不能安装或启动其他instrumentation覆盖这两台设备；只读进度安全。测试完成需逐台检查完整8h elapsed、最后帧覆盖、公开片段真实保存、全部故障/间断和设置恢复后，才能决定任务卡验收。

当前为运行中，不宣称8h已通过。模拟器电量不作为手机功耗/温度结果；真实蓝牙/来电/厂商省电与自然手机质量留待用户接入实体手机。8h主循环之后另行验证撤销前台条件、进程终止和恢复，不能在被杀进程后悄悄重开麦克风。
