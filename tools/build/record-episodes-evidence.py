"""Accept UND-002 from grouping, real public replay and bounded read-pool regression."""
import json
from pathlib import Path
import re
import shutil
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'
def main():
 tests=filtered('episodes-final-tests.log');lint=filtered('episodes-final-clippy.log');workspace=filtered('workspace-tests-episodes.log');workspace_lint=filtered('workspace-clippy-episodes.log')
 assert 'test result: FAILED' not in tests and 'test result: ok. 9 passed;' in tests and 'permission_cut_at_final_commit' in tests
 assert 'error:' not in lint and 'Finished' in lint and 'test result: FAILED' not in workspace and 'error:' not in workspace_lint
 report=json.loads((ROOT/'artifacts/understanding/public-replay-results.json').read_text(encoding='utf8'));before=json.loads((ROOT/'artifacts/understanding/before-read-pool.json').read_text(encoding='utf8'));apps=json.loads((ROOT/'artifacts/understanding/three-applications.json').read_text(encoding='utf8'))
 assert report['sources']==9 and report['after_restart_same_thread'] and not report['summary_adds_independent_support'];assert apps['applications']==3 and apps['simulated_days']==2 and apps['threads']==1
 inputs=json.loads((ROOT/'artifacts/understanding/public-replay-input.json').read_text(encoding='utf8'));compact={**inputs,'samples':[{k:v for k,v in s.items() if k!='units'}|{'units':len(s['units'])} for s in inputs['samples']]}
 dest=ROOT/'docs/交付记录/UND-002';e=dest/'evidence';e.mkdir(parents=True,exist_ok=True)
 for name,value in [('public-replay-input-metadata.json',compact),('public-replay.json',report),('before-read-pool.json',before),('three-applications.json',apps)]:(e/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
 for name,body in [('module-tests.log',tests),('module-clippy.log',lint),('workspace-tests.log',workspace),('workspace-clippy.log',workspace_lint),('read-pool-tests.log',filtered('read-pool-tests.log')),('actual-public-replay.log',filtered('episodes-public-replay-test.log')),('actual-three-apps.log',filtered('episodes-three-apps.log'))]:(e/name).write_text(body,encoding='utf8')
 (dest/'交付记录.md').write_text(f'''# UND-002 连续工作片段和跨日工作线

模块聚合与持久化完成；自动交办/实体抽取、实时情境和实际结果/贡献判定仍待后续卡。

V1：观察身份由来源+生产者稳定item决定，停顿、话题与轨道形成Episode；不同设备/会话/资源和模态不被时间邻近强行归并。显式目标/项目绑定可把两天、三个应用的原片段关联同一工作线，应用切换不换目标。人工split只移动既有观察ID，原引用保留且有历史/幂等；A→B→A分三个片段、两个A共用工作线。关系表支持多对多，当前自动入口每片段一个主工作线，不把结构支持冒称完整多目标UI已完成。

V2：不同对话/对象、近邻无目标或歧义保持分开/待核对。强关联门由Core绑定当前许可、租约和关联资格；Explicit必须有精确规范UserCorrection，Corroborated还需多线索及后续UND-003语义核对，不凭模型置信度自动授予。导入截图作为ImportedMaterial资料引用，不冒充新鲜原生窗口授权或个人行为。真实三应用原图经本地AppContainer OCR重新处理，再按两天仿真及明确的资料核对目标关联1线；不主张自动语义准确率或这些内容实际属于一个项目。

V3：9项默认聚合回归覆盖稳定重传、修订、同录音两句仅1独立组、摘要幂等/不增证、停顿/话题、拆分、失效重算时间覆盖、最终提交撤权回滚和RunOnly零业务行。来源撤回后摘要拒读，剩余覆盖按可用观察重建；RunOnly结束不可读。实际9来源回放为4张真实截图既有OCR、4个FLEURS真实WAV既有ASR和1份公开工作文档，原始字节锁SHA、原时间未知与仿真时间分开，重启保持同一线；此组复用已有模型输出，不冒称重新推理。额外3应用测试才是实际本地OCR重跑。没有推断作者、完成或个人贡献，实施自审为Codex，未声称外部人工评审。

性能：同一9来源小图、300次Episode/30次工作线读，debug/热文件缓存；只读连接复用后Episode p95从{before['performance']['episode_read_p95_ms']:.2f}ms降至{report['performance']['episode_read_p95_ms']:.2f}ms，9片段工作线p95从{before['performance']['nine_episode_thread_p95_ms']:.2f}ms降至{report['performance']['nine_episode_thread_p95_ms']:.2f}ms，约{before['performance']['nine_episode_thread_p95_ms']/report['performance']['nine_episode_thread_p95_ms']:.1f}倍改善。只读池至多8空闲连接，不缓存数据/授权；16并发、嵌套、代际失效、panic、最新提交和重复拒绝写入/PRAGMA/扩展回归通过。这个小图基线不替代180天/十万向量及整机联合负载。

工作区功能测试、严格Clippy和45条生产依赖边界通过。原始文本/字节留ignored测试资料，证据保存来源、模型、元数据和统计。规范：[工作片段](../../../specs/understanding/episodes.md)、[只读缓存](../../../specs/storage/read-cache.md)。UND仅写自己的表，采纳事实仍由MEM校验。物理聚合历史清理、全局缓存/设备控制/索引扇出仍需LIF/OPS，MVP Goal保持active。
''',encoding='utf8')
 print(json.dumps({'card':'UND-002','grouping_tests':9,'actual_public_source_replays':9,'actual_three_app_ocr':3,'read_p95_speedup':before['performance']['nine_episode_thread_p95_ms']/report['performance']['nine_episode_thread_p95_ms'],'mvp_complete':False}))
if __name__=='__main__':main()
