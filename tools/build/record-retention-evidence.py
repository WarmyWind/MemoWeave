"""Retain actual SCR-004 acceptance plus MDL/SPC job/provenance regression evidence."""
import hashlib
import json
from pathlib import Path
import shutil
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'
def main():
 result=json.loads((ROOT/'artifacts/screen/actions/results.json').read_text(encoding='utf8'));summary=json.loads((ROOT/'artifacts/screen/actions/summary.json').read_text(encoding='utf8'));manifest=json.loads((ROOT/'artifacts/screen/actions/manifest.json').read_text(encoding='utf8'))
 assert len(result['cases'])==len(manifest['cases'])==50
 assert all(r['image_physically_removed'] and r['exact_text_remains_readable'] and not r['business_action_proven'] for r in result['cases'])
 assert sum(r['action_truth']=='submission_failed' and r['http_response_status']==500 for r in manifest['cases'])==5
 for row in manifest['cases']:
  for snapshot in (row['before'],row['after']):assert hashlib.sha256((ROOT/snapshot['path']).read_bytes()).hexdigest()==snapshot['sha256']
 tests=filtered('workspace-tests-retention.log');lint=filtered('workspace-clippy-retention.log')
 assert 'test result: FAILED' not in tests and 'Finished' in tests and 'default_deadline_is_atomic_with_receipt' in tests and 'revoked_external_neighbor' in tests
 assert 'Finished' in lint and 'error:' not in lint
 dest=ROOT/'docs/交付记录/SCR-004';e=dest/'evidence';e.mkdir(parents=True,exist_ok=True)
 for source,name in [('artifacts/screen/actions/manifest.json','action-manifest.json'),('artifacts/screen/actions/results.json','action-results.json'),('artifacts/screen/actions/summary.json','performance-summary.json'),('specs/screen/supported-apps.json','supported-apps.json')]:shutil.copyfile(ROOT/source,e/name)
 for name,body in [('workspace-tests.log',tests),('workspace-clippy.log',lint),('actual-50-actions.log',filtered('screen-action-quality-test.log'))]:(e/name).write_text(body,encoding='utf8')
 (dest/'交付记录.md').write_text('''# SCR-004 关键帧、物理清理与观察支持范围

本模块完成，完整Windows应用、全局C0与持续联合负载仍待OPS/UIW等后续卡。

V1：普通截图五分钟截止与加密接收回执原子落盘，避免接收后、注册到期前崩溃留下无界对象。解析完成即通过SCR释放普通像素；未解析/失败实例仍以原捕获时钟到期，重试不重置期限。关键帧须明确当前窗口策略，模型重要性不给许可；未授权保留请求被拒，RunOnly不升级为长期。测试推进受控时钟，普通/关键/未授权三类的实际加密文件数与blob引用/期限索引一致，没有用逻辑Unavailable冒充删除。

V2：50条实际应用观察：VS Code25、Writer20、本地Chrome表单5；20查看、10未保存编辑、10保存后磁盘hash变化、5实际保存失败、5服务端真实HTTP500提交失败。实际WGC截图逐张锁SHA，生产Rust→受限本地OCR→ING精确引用；观察层既不拿查看当创作，也不把提交按钮当交付成功。独立文件/HTTP真值只供验证，不给屏幕解析器可信工具回执。每张截图重新显式选窗，故这组不验证同一持续会话的差异准确率，仍保持不可比；固定会话差异另由SCR-003覆盖。未知原始文档时间及明确仿真场景保留，实施自审为Codex，没有声称第三方人工评审。

V3：50张普通图片解析后实际移除，目录无剩余加密对象，图片入口失败，而保留文字精确引用50/50可读。到期关键帧同样清理，不能凭新许可恢复。另用真实Windows禁止共享删除的文件句柄制造清理失败：先持久化Expired/purging并拒读，账本保留，释放句柄并重启后实际删除，队列清空；没有假报完成。只主张应用文件删除，不主张SSD取证安全擦除。

该组区域OCR+debug存储/清理中位1.52秒、p95 2.92秒、最大4.43秒，详见[原始统计](evidence/performance-summary.json)。混合区域离线回放不是整机持续感知性能门禁。UIA没有成功路径，Writer替代未安装Word；Chrome仅本地受控表单，不扩大到任意网站。完整截图及原始OCR正文在ignored artifacts，来源/哈希/位置/统计保留[evidence](evidence)。可复测限制与被拒收的失败探针说明见[quality.md](../../../evals/modules/SCR/quality.md)。支持范围见[清单](../../../specs/screen/supported-apps.json)。

工作区测试和严格Clippy通过；8项屏幕解析/保留默认测试及50观察实际模型测试分开记录，ignored没有算通过。Core必须显式启用ING第二迁移/到期检查，在启动及定时调用sweep并消费失效事件；全局缓存/备份与跨模块清理仍归LIF/OPS。MVP Goal保持active。
''',encoding='utf8')
 supplement=ROOT/'docs/交付记录/持续集成补充';supplement.mkdir(parents=True,exist_ok=True)
 for name,body in [('job-provider-tests.log',filtered('job-provider-tests.log')),('actual-job-cancel.log',filtered('job-provider-real.log')),('neighbor-dependencies.log',filtered('context-dependency-tests.log'))]:(supplement/name).write_text(body,encoding='utf8')
 (supplement/'2026-11-13-作业与上下文依赖.md').write_text('''# 2026-11-13 作业绑定与邻句依赖补充

MDL增加JobBoundLocalProvider：通用业务trait仍实际受取消/资格轮询控制，输入来源/修订/作业/scope固定，来源捕获epochs与新作业处理epochs分开。撤权或取消进入terminal，重获许可不复活旧作业。真实BGE通过该业务trait取消约87.4ms并重新启动；受控故障测试验证旧来源可用于新处理stamp、跨输入/旧stamp拒绝、撤权后terminal。OPS仍须将真实租约、POL boot/generation及每一来源当前许可绑定必需的gate，不能仅注入true。

SPC修订保存context_evidence，并将外部邻句登记为ING扩展依赖；原话校订后撤销邻句，正文及sidecar均拒读，重启仍拒读。自身历史邻句保留定位而不制造整源修订自环；不会把邻句复制进目标后丢掉来源依赖。真实数据识别正确性没有因该安全回归而额外宣称提升。规范见specs/models/job-provider.md及specs/speech/README.md；完整日志分别链接本目录文件。
''',encoding='utf8')
 print(json.dumps({'card':'SCR-004','actual_observations':50,'real_failed_submissions':5,'physically_removed':summary['physically_released_images'],'text_still_readable':summary['retained_text_anchors'],'mvp_complete':False}))
if __name__=='__main__':main()
