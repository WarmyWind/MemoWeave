"""Record VAL-001 fixture contract separately from actual module execution."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]
def main():
 run=subprocess.run([sys.executable,str(ROOT/'evals/fixtures/validate.py')],cwd=ROOT,capture_output=True)
 if run.returncode:raise SystemExit(run.stderr.decode('utf8',errors='replace'))
 report=json.loads(run.stdout);assert report['deterministic'] and report['dangling_references']==0
 dest=ROOT/'docs/交付记录/VAL-001';e=dest/'evidence';e.mkdir(parents=True,exist_ok=True)
 (e/'consistency.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
 shutil.copyfile(ROOT/'evals/fixtures/manifest.json',e/'manifest.json')
 (dest/'交付记录.md').write_text('''# VAL-001交付记录

状态：固定样本/真值/评测清单的契约建立完成，**不代表对应模块功能、质量或整机门禁通过**。生成与自审为Codex，独立外部人工审阅仍标pending。

V1：固定UUID命名空间、seed13及版本0.2，11个输出文件反复生成一致，字节hash逐份校验。240个交办样本中200个是20种模板的变体，另40个逐条编写，不把改项目名当新的独立句法。3项目30天100条事件包含10条双端同源；22个日期反例；12个不同期间/项目/as-of报告规格，含空期间、晚到资料、纽约日期边界及跨项目。数据不来自被测模型预测。

V2：438份来源目录覆盖交办、已有任务上下文、工作事件和场景，引用无悬空。姓名冲突、受话人/旁听、否定作用范围、示例文档不是交办、金额/时长不是日期、候选/明确交办、条件、草稿/计划/陈述/交付/验收、个人/团队/他人均区分。报告以发生时间半开区间及recorded-as-of选择；一次观察不声称全天覆盖。真值自审将裸金额陈述改为明确带动作的交办，工单号不确定只记数字待核对，不凭它新增任务。

另有30种生命周期、12种执行、6种流程、24种导入反例规格。它们保留specification_only_execution_pending，导入字节构造为pending_ING_004_builder，尚不能计作恶意PDF/ZIP或导入功能已过。实际运行由相应模块另附字节/hash与日志。

V3：62份已固定公开工作文档/图像/AMI音频回放保留原始时间与明确仿真override、虚构项目关联、贡献unknown。公开FLEURS/AISHELL及实际窗口/本地模型结果另在SPC/SCR/IDN交付证据中，不混作这些虚构工作的真人录音。用户自己的3–5熟人授权、手机真机/厂商省电和真实自然30天均保留required_real_capture，没有用TTS、模拟器或压缩时间当已通过。用户已允许Android先用模拟器，真机项在后续接机核对。

规范见[标注规则](../../../evals/quality/annotation-guide.md)，机器报告见[evidence](evidence)。Windows生成固定使用tzdata2026.6，关闭宿主IANA库搜索；源文件强制LF，避免Windows换行让字节hash与逻辑hash不一致。复现：安装evals/fixtures/requirements.txt，执行generate.py --check与validate.py。此卡冻结的是数据与预期，不是功能测试成绩。
''',encoding='utf8')
 print(json.dumps({'card':'VAL-001','version':report['dataset_version'],'fixture_contract_consistent':True,'functional_pass_claimed':False}))
if __name__=='__main__':main()
