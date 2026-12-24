"""Freeze the tested identity contract and honest CAM++ probe limits."""
import json
from pathlib import Path
import shutil
import subprocess
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
def main():
 dest=ROOT/'docs/交付记录/IDN-001';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
 tests=filtered('identity-contracts.log');assert '4 passed; 0 failed' in tests
 lint=filtered('identity-clippy.log');assert 'Finished' in lint and 'error:' not in lint
 real=filtered('identity-real-test.log');assert '1 passed; 0 failed' in real
 for name,value in [('contracts.log',tests),('clippy.log',lint),('real-camplus.log',real)]: (evidence/name).write_text(value,encoding='utf8')
 report=json.loads((ROOT/'artifacts/identity/embedder-probe.json').read_text(encoding='utf8'));assert report['feature_dimension']==192 and report['quality_unknown_refused'] and report['cross_space_refused']
 shutil.copyfile(ROOT/'artifacts/identity/embedder-probe.json',evidence/'embedder-probe.json')
 shutil.copyfile(ROOT/'artifacts/identity/probe-source.json',evidence/'public-provenance.json')
 schema=subprocess.run([str(ROOT/'target/debug/identity-schema.exe')],cwd=ROOT,capture_output=True,check=True).stdout
 assert json.loads(schema)['title']=='IdentityContract';(ROOT/'specs/identity/identity.schema.json').write_bytes(schema.replace(b'\r\n',b'\n'))
 (dest/'交付记录.md').write_text('''# IDN-001交付记录

状态：契约与本地CAM++技术探针完成。登记仓库、开放集匹配、局部身份纠正尚未完成；不宣称已识别真实熟人。

V1：匿名簇、MEM PersonRef、ProfileVersion、IdentityMatch及IdentityRevision独立；同名人物仍为不同实体，设备ID不参与人物断言，任何匹配均不能授权。unknown/needs_review不携带已断言人物；自动匹配需阈值版本，人工确认需另附证据。当前仅形状验证，后续存储还须核实真实用户证据，不能由模型伪造确认。

V2：过短、低SNR、重叠、削波和未知质量均有拒识原因。真实公开音频经生产SpeakerEmbedder在未知质量时拒识；受控探针显式设置SNR/重叠参数后才调用实际AppContainer CAM++3次，得到192维归一化特征。同输入重复余弦>0.99999。探针质量值是控制输入，**不是实际SNR/重叠检测成绩**；自动质量评估由IDN-002/003继续完成。

V3：权重/转换/预处理/runtime组成完整空间ID，同维度不同空间直接拒绝；Profile也不允许混空间、重复登记样本、零向量或非有限值。CAM++真实模型和许可已经固定到manifest；16kHz单声道、CPU4线程，细节见specs/identity/README.md。真实探针逐次延迟保留在evidence/embedder-probe.json，包含端口及worker处理，不是泛化性能或身份准确率。

4个契约测试、1个显式实际模型测试、Clippy通过，证据见[evidence](evidence)。原始公开录音时间未知，仿真时间独立标记，没有采集真实用户麦克风。Schema见[identity.schema.json](../../../specs/identity/identity.schema.json)。
''',encoding='utf8')
 probe=ROOT/'evals/modules/IDN/embedder-probe.md';probe.write_text('# CAM++端口探针\n\n真实受限本地模型与契约证据见[IDN-001](../../../docs/交付记录/IDN-001/交付记录.md)。本探针不测真人身份准确率，不把受控质量参数当自动SNR/重叠检测。完整模型空间、许可及输入要求见[规格](../../../specs/identity/README.md)。\n',encoding='utf8')
 print(json.dumps({'schema_exported':True,'contract_tests':4,'actual_appcontainer_probe':True}))
if __name__=='__main__':main()
