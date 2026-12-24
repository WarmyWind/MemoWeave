"""Record IDN-002 only after actual local enrollment and lifecycle boundary checks."""
import json
from pathlib import Path
import re
import shutil
import subprocess
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
def main():
 dest=ROOT/'docs/交付记录/IDN-002';e=dest/'evidence';e.mkdir(parents=True,exist_ok=True)
 tests=filtered('identity-all-tests.log');assert 'test result: FAILED' not in tests and 'raw_permission_cut_at_commit' in tests
 passed=sum(int(n) for n in re.findall(r'test result: ok\. (\d+) passed;',tests));assert passed==10
 real=filtered('identity-real-enrollment-test.log');assert '1 passed; 0 failed' in real
 lint=filtered('identity-enroll-clippy.log');assert 'Finished' in lint and 'error:' not in lint
 blob=filtered('blob-remove-tests.log');assert '1 passed; 0 failed' in blob
 for name,body in [('identity-tests.log',tests),('real-enrollment.log',real),('clippy.log',lint),('blob-remove.log',blob)]: (e/name).write_text(body,encoding='utf8')
 report=json.loads((ROOT/'artifacts/identity/real-enrollment.json').read_text(encoding='utf8'));assert report['accepted']>=1
 for row in report['outcomes']:
  if row['accepted']:assert row['feature_dimension']==192 and row['no_sample_audio_blob'] and row['transient_input_dropped'] and row['ten_replays_same_sample']
 shutil.copyfile(ROOT/'artifacts/identity/real-enrollment.json',e/'real-enrollment.json');shutil.copyfile(ROOT/'.local/idn-enrollment-real-input.json',e/'public-selection.json')
 schema=subprocess.run([str(ROOT/'target/debug/identity-schema.exe'),'enrollment'],cwd=ROOT,capture_output=True,check=True).stdout
 assert json.loads(schema)['title']=='EnrollmentContract';(ROOT/'specs/identity/enrollment.schema.json').write_bytes(schema.replace(b'\r\n',b'\n'))
 (dest/'交付记录.md').write_text('''# IDN-002交付记录

状态：显式登记、纯净样本准入与独立特征/原音保留模块完成；未完成开放集阈值或自动重叠检测，不表示已识别真人身份。

V1：只有MEM当前Person实体及独立可用的UserCorrection精确同意资料才能登记，绑定人物、音段/版本、长期特征、是否另保留原音和单说话人核对。生产端口实际调用本地VAD，再估计语音/非语音能量比、有效语音时长及削波，复检模型/修订/epochs/scope/完整覆盖后调用CAM++。登记要求至少8秒有效语音，SNR≥10dB，非语音不足0.5秒则未知，削波≤2%；过短/低SNR/未知/重叠等拒识原因独立。单说话人由明确人工核对，不能把它写成自动重叠分类正确率。初始参数尚待IDN-003校准。

V2：实际SQLCipher存储样本/特征/版本及独立回执，CAS/唯一片段阻止重复登记；收据只含ID和计数，不复制向量/PCM。feature-only不创建登记音频blob，结束RunOnly后输入不可读而独立授权的特征继续可用。若选保留，额外加密保存该段，并以独立回放许可访问；撤销回放不撤销特征。原始会议来源按另一本来许可独立保留，不能冒称已经全局删除。提交边界撤回回放许可时，事务回滚且实际准备的未提交blob被移除，原来源保持可用。STO单blob删除的路径越界/幂等/其他blob保全也独立测试。

V3：10次同operation重试保留同sample_id，不新增模型调用；新job也不能把同段重复入样本。10次高余弦读取不产生登记写入，匹配端口没有自动学习接口。跨录音流/不同原字节hash计建议样本独立性，至少2份/20秒有效语音仅表示建议数量目标，不是识别准确率通过；不同编码同源仍由ING归并/后续校准核对。

真实链路用2份固定版本FLEURS读句录音：实际Silero→质量→CAM++→加密特征；各自挂不同的虚构人物，不假定真实同一说话人。原始录制时间未知、仿真发生时间独立；原始公开夹具在应用profile外保留用于复测。两份登记均无原音blob，输入结束后特征可读，10次重放不调用真实模型。SNR为VAD条件估计，不是已知噪声真值；未拿TTS或虚构人名当身份泛化成绩。

10项默认模块测试、1项显式实际模型登记测试、单blob删除测试和Clippy通过，见[evidence](evidence)。规范见[identity README](../../../specs/identity/README.md)，Schema为specs/identity/enrollment.schema.json。规范PCM为当前输入端口，WAV等容器由ING-004授权解码后接入；完整UI/录音设备/删除重建/系统权限与租约仍需后续卡装配。特征历史物理删除不能以逻辑拒读代替。
''',encoding='utf8')
 print(json.dumps({'card':'IDN-002','default_tests':passed,'actual_public_enrollments':report['accepted'],'schema_exported':True}))
if __name__=='__main__':main()
