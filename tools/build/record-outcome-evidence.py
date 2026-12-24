"""Record deterministic work-stage and actual file-proof consumer evidence."""
from pathlib import Path
import hashlib
import json
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'
def main():
    logs={name:filtered(name) for name in ['outcomes-tests.log','workspace-outcomes-tests.log','outcomes-clippy.log']}
    for name,text in logs.items():assert 'error:' not in text and 'test result: FAILED' not in text,name
    assert '7 passed; 0 failed' in logs['outcomes-tests.log'] and 'OUTCOME_STAGE_TRUTH cases=24 severe_false_completion=0' in logs['outcomes-tests.log']
    assert 'actual_exe_verified_file_proof' in logs['outcomes-tests.log'] and 'Doc-tests memoweave_understanding' in logs['workspace-outcomes-tests.log'] and 'Finished' in logs['outcomes-clippy.log']
    schema_log=(ROOT/'.local/outcome-schema.log').read_text(encoding='utf8');schema=json.loads(schema_log[schema_log.index('\n{')+1:] if '\n{' in schema_log else schema_log)
    assert schema['title']=='WorkEventRecord'
    (ROOT/'specs/understanding/outcomes.schema.json').write_text(json.dumps(schema,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    dest=ROOT/'docs/交付记录/UND-005';evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,text in logs.items():(evidence/name).write_text(text,encoding='utf8')
    files=list((ROOT/'crates/understanding/src').rglob('*.rs'))+list((ROOT/'crates/understanding/migrations').glob('*.sql'))+[ROOT/'crates/understanding/tests/outcomes.rs']
    (evidence/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in files},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# UND-005 工作行动、产物阶段与个人贡献

模块实现与最小真实文件回执消费者验证完成；实施、自审：Codex，外部独立人工评审未进行。规范为[工作事件增量契约](../../../specs/understanding/outcomes.md)，迁移2只写UND表。

V1：7项模块测试通过。24条显式开发真值（6类规则×4个条件标记）覆盖查看、编辑输入、提交尝试/失败、计划和保存，规则严重错完成0；另5类回执范围及用户交付/验收/失败确认、不同/相同前后文本、缺对象、原发生12日/获知13日通过。测试来源为虚构逻辑输入，不是实际屏幕抓取、ASR或新模型推理，不能宣称自然语言理解泛化。已接受原生感知能力与正式Core装配必须另行集成。

V2：模型ToolVerified/receipt自报、无Core登记、资料伪装工具通道、其他证据回执借用、文件存在推断用户作者、回放以及当前事实变动均拒绝。真正EXE在本机NTFS原子保存DOCX并独立回读，经受控登记→ING→片段→UND写为SavedCopy/ToolVerified/AgentAssisted，未扩张为Delivered/Accepted。对外交付/接收回执只做范围契约测试，未实现实际发送。

V3：团队结果清除个人actor；本人仅核对两项数据为有限Collaborative，查看他人成果为ReviewedOthers；记录参与环节/范围/证据，不把整队成果算个人。人类局部内容变化才可能SelfAuthored，身份未知不回填设备所有人。

相同逻辑动作更换operation/proposal ID重投十次仅一行，要求—反馈允许缺少中间步骤，不造交付。R1事件SQL零行且memory_seq不变，结束后不可读；来源撤权、最后序列化门禁与角色/范围变化拒读。POL epoch改变后仍按当前权限重核历史，不凭旧epoch永久隐藏合法记录。工作事件投影不增加独立支持。工作区all-features与严格Clippy通过；真实模型ignored未算通过。完整OPS/UI、TSK核验投影、RET期间枚举与LIF清理仍待后续，MVP Goal保持active。
''',encoding='utf8')
    print(json.dumps({'card':'UND-005','module_tests':7,'stage_truth_cases':24,'mvp_complete':False}))
if __name__=='__main__':main()
