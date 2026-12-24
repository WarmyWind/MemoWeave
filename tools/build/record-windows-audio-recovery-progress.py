"""Archive WAC-004 real recovery evidence without bypassing WAC-003 acceptance."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
folder=ROOT/'.local/windows-audio-endurance-2283ca15-070a-4ed5-a52c-e941f25ab241'
def filtered(name):return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def main():
    cold=json.loads((folder/'cold-readback.json').read_text());assert cold['sources']==17 and cold['actual_new_process_sqlcipher_dpapi_blob_readback'] and cold['verified_raw_bytes']==20576382
    short=json.loads((folder/'result.json').read_text());assert short['sources']==17 and short['transcript_commits']==13 and short['wall_seconds']>=60
    fault=filtered('wac-native-durable-faults-final.log');assert '2 passed; 0 failed' in fault and 'actual_process_deaths=2' in fault and 'independent_replay_processes=20' in fault
    dest=ROOT/'docs/交付记录/WAC-004';ev=dest/'evidence-progress';ev.mkdir(parents=True,exist_ok=True)
    for name in ['cold-readback.json','result.json','input-trace.json']:(ev/('durable-short-'+name)).write_bytes((folder/name).read_bytes())
    for name in ['wac-native-durable-faults-final.log','wac-durable-cold-readback-final.log','wac-durable-short-driver.log','wac-durable-clippy.log']:(ev/name).write_text(filtered(name),encoding='utf8')
    paths=['crates/capture-audio-windows/examples/continuous-audio.rs','crates/capture-audio-windows/examples/continuous-audio-inspect.rs','crates/capture-audio-windows/tests/durable_faults.rs','crates/capture-audio-windows/Cargo.toml']
    (ev/'recovery-source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'实施中.md').write_text('''# WAC-004 实施中，未验收

2026-11-14：两小时真值公开工作脚本、实际WASAPI/ING/本地Silero/SenseVoice性能已完成，详细标量对账见[连续运行报告](../../../evals/modules/WAC/continuous-run.md)。首次2h研究harness的profile标识没有持久化，不作为冷恢复证据。

改进harness后另跑实际60秒双进程轨：17来源/13次转录；生产DPAPI保护profile与非秘密ID保存。原采集进程完全退出后，独立Rust进程重新解密SQLCipher及17份原件、20576382字节，逐份完整hash/长度相符。这个短测的输入trace/固定二进制与2h分别归档，不能把修改后的源码当旧运行pin。

新增实际原生自身进程静音捕获、2个真正退出93的子进程：ING与独立原件读回后、Stored ACK前；Stored ACK落盘后。分别再起10个独立重放进程，合计20次；每场景始终1来源、原始WAV字节保持，Stored=true/Processed=false，DPAPI、加密chunk spool和回执跨进程核对。不读取自然麦克风，不把静音故障用例当ASR质量。

另实际原生采集两份独立片段，在隔离SQLite分配上限场景触发新来源持久化失败，不给新收据；已有原件重启仍可读取。元数据分配压力明确编写，未填宿主卷或更改用户磁盘权限。STO-005另以直接SQL验证实际SQLITE_FULL错误码；ING面向消费者只公开Persistence错误，不伪称获得内部错误码。2项真实ignored专项均显式执行通过，严格Clippy通过。

前置WAC-003仍在进行，真实OS锁屏/物理设备切换等支持边界未全验；完整Root装配也未完成。因此本卡保持未验收，整体MVP未完成。证据不含DPAPI材料、音频、模型输入输出正文或主库。
''',encoding='utf8')
    print(json.dumps({'wac_004_accepted':False,'actual_native_fault_cases':2,'actual_process_deaths':2,'independent_replay_processes':20,'cold_readback_sources':17,'cold_readback_bytes':cold['verified_raw_bytes']}))
if __name__=='__main__':main()
