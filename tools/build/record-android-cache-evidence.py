"""Archive actual local Android inference/codec/Keystore tests and two real app-process deaths."""
from pathlib import Path
import json,hashlib,re,shutil
ROOT=Path(__file__).resolve().parents[2]
def main():
    tests=(ROOT/'.local/android-cache-tests.log').read_text(encoding='utf8');assert 'OK (3 tests)' in tests and 'AND_STREAM actual_vad_opus_cache=true' in tests
    metrics=re.search(r'AND_CACHE_REAL cases=12 .*?vad_max_delta=([\d.Ee+-]+).*?case_total_p95_ms=([\d.Ee+-]+) vad_rtf_p95=([\d.Ee+-]+) opus_rtf_p95=([\d.Ee+-]+) process_pss_kib=(\d+)',tests);assert metrics
    fixture=json.loads((ROOT/'.local/android-fixture-summary.json').read_text(encoding='utf8'));assert fixture['cases']==12
    dest=ROOT/'docs/交付记录/AND-002';ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    names=['android-cache-tests.log','android-cache-build.log','android-fixture-summary.json','android-cache-crash-encoding.log','android-cache-crash-before_manifest_commit.log','android-tls-server.log','android-tls-client.log']
    for name in names:
        source=ROOT/'.local'/name;content=source.read_text(encoding='utf8')
        if 'crash-' in name:assert 'actual_process_killed=true' in content and 'OK (1 test)' in content
        elif name=='android-tls-client.log':assert 'AND_TLS actual_android_jsse=true' in content and 'OK (1 test)' in content
        shutil.copyfile(source,ev/name)
    paths=list((ROOT/'apps/android/app/src').rglob('*.kt'))+[ROOT/'specs/android/cache.md',ROOT/'apps/android/app/build.gradle.kts']
    (ev/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(paths)},indent=2)+'\n',encoding='utf8')
    summary={'cases':12,'public_clips':8,'controlled_variants':4,'vad_max_probability_delta':float(metrics[1]),'case_total_p95_ms':float(metrics[2]),'vad_rtf_p95':float(metrics[3]),'opus_rtf_p95':float(metrics[4]),'process_pss_kib':int(metrics[5]),'actual_process_deaths':2,'corrupt_or_uncommitted_ack':0}
    (ev/'metrics.json').write_text(json.dumps(summary,indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text(f'''# AND-002 本地VAD/Opus及加密离线缓存

实施、自审：Codex。API35 Pixel4轮廓隔离模拟器、宿主麦克风关闭；ORT Android1.24.3 CPU1线程，固定Silero SHA、MediaCodec Opus24kbps/MediaMuxer Ogg、真实AndroidKeyStore AES256/GCM。[实现规范](../../../specs/android/cache.md)。模型、公开原PCM均在ignored目录，由固定来源/图SHA准备脚本生成，不随git提交；测试APK显式打包公开资料，生产APK不打包测试音频。

V1：8份已锁定AISHELL/FLEURS公开片段及4个静音/短句/带停顿长句/低增益受控变体，共12例{fixture['audio_seconds']:.3f}秒。并非8场独立会议，原始未知日期未伪造。实际Android模型逐帧与PC同图参考对照最大概率差{float(metrics[1]):.8f}；13个分段符合SPC边界/垫片与原始坐标。全部12例真实Opus/Ogg，独立MediaExtractor+MediaCodec解码时长误差小于150ms；实际Keystore加密保存和认证读回。另流式AudioPipeline经真实VAD→分段→有界队列→Opus→cache新增1段，保存前未推进主机ACK。

单例总链路含模型加载/编码/独立解码/加密校验P95 {float(metrics[2]):.3f}ms；VAD计算RTF P95 {float(metrics[3]):.6f}，Opus编码RTF P95 {float(metrics[4]):.6f}，进程PSS {int(metrics[5])/1024:.2f}MiB。12例使用nearest-rank P95，最高值包含150ms短句的初始化成本；不是自然手机或8小时功耗成绩。模型准确率对照的是同图跨运行时一致性，不是独立人工VAD质量真值。

V2：实际应用进程在已产生编码包的encoding边界及.new fsync后/manifest rename前分别kill，instrumentation观察Process crashed；随后不同PID恢复。两次均未增加已保存条目、未确认待提交ID，前一阶段没有有内容的命名明文临时文件；提交前阶段清理1份加密孤儿.new。另异常返回模拟事务失败、篡改GCM字节拒读、幂等重投等实质测试通过。codec scratch在写数据前unlink，真实死亡由内核关闭。

V3：配置容量不足时抛CacheFull，既有唯一已存原音保留；无环形文件覆盖、未获主机ACK不会主动淘汰。元数据/音频同一AEAD文件，读回后才增加saved_on_phone；启动先认证缓存，再允许录音。按文件计数避免每保存一段都重解密全库；512MiB默认上限、固定PCM环、1个编码线程/2个等待任务均有界。完整同步后的删除/远端控制及临时用途保留仍由AND-003/LIF接入，不以加密代替用途控制。

3项实质instrumentation、2次独立实际进程死亡恢复、最终构建/Android Lint通过。补充同一模拟器以不可导出Keystore Ed25519私钥连接真实Rust TLS1.3服务：固定证书/名称、签名、配对、重放拒绝、重连及撤销后拒连通过；修复Android默认未初始化JCA生成器，使用显式alias/曲线的AndroidKeyStore。该成绩仅认证通道，不是SYN-003可靠存储ACK，也未宣称配对/同步产品UI完成。手机实体性能/OEM/蓝牙/自然远场仍未验证，Goal保持active。
''',encoding='utf8')
    (ROOT/'evals/modules/AND/cache.md').write_text('# Android本地语音与缓存验收\n\n运行准备脚本 `prepare-android-models.py`、`prepare-android-fixtures.py` 后构建app/androidTest；在隔离API35模拟器执行CachePipelineTest及 `verify-android-cache-crash.py`。实际双端TLS执行 `verify-android-tls.py`，需要已构建Rust pairing-probe示例。测试资料和模型来源及各性能分母见[交付记录](../../../docs/交付记录/AND-002/交付记录.md)。\n',encoding='utf8')
    print(json.dumps(summary))
if __name__=='__main__':main()
