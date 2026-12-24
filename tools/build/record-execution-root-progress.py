"""Progress evidence, not EXE-004/OPS acceptance: exact production ports + actual Codex, no full UI claim."""
from pathlib import Path
import hashlib,json,shutil
ROOT=Path(__file__).resolve().parents[2]
def clean(source,target):
    raw=source.read_text(encoding='utf8',errors='replace');target.write_text('\n'.join(line for line in raw.splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n',encoding='utf8')
def main():
    probe=json.loads((ROOT/'artifacts/execution/backend-probe.json').read_text(encoding='utf8'));assert probe['passed'];backend=probe['cases'][0]['result']['probe']['backend'];assert backend['harness_version']=='0.169.0'
    isolation=json.loads((ROOT/'artifacts/execution/isolation.json').read_text(encoding='utf8'));assert isolation['private_canary_leaks']==0 and isolation['network_requests']==0 and isolation['canary_file_unchanged']
    actual=json.loads((ROOT/'artifacts/execution/root-preparation.json').read_text(encoding='utf8'));assert actual['actual_codex'] and actual['actual_policy_budget_gateway'] and len(actual['verified_files'])==len(actual['registered'])==2 and not actual['externally_delivered']
    dest=ROOT/'docs/交付记录/EXE-004/evidence-progress';dest.mkdir(parents=True,exist_ok=True)
    for name in ['backend-probe.json','isolation.json','mcp-configuration.json','root-preparation.json']:shutil.copyfile(ROOT/'artifacts/execution'/name,dest/name)
    for name in ['exe-root-backend-probe.log','exe-root-backend-probe-0169.log','exe-isolation-0169.log','exe-mcp-0169.log','root-handoff-tests.log','root-task-handoff-tests.log','root-actual-codex-0169.log','root-production-clippy.log']:clean(ROOT/'.local'/name,dest/name)
    (dest/'source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for folder in ['crates/app-runtime','crates/execution/src','workers/execution'] for p in (ROOT/folder).rglob('*') if p.is_file() and p.suffix in ['.rs','.py','.toml']},indent=2)+'\n',encoding='utf8')
    path=ROOT/'specs/execution/supported-backends.json';support=json.loads(path.read_text(encoding='utf8'));row=support['backends'][0]
    previous=support.setdefault('previously_validated',[])
    if row['harness_version']!='0.169.0' and not any(p['harness_version']==row['harness_version'] for p in previous):previous.append({'harness_version':row['harness_version'],'protocol_sha256':row['protocol_sha256'],'evidence':'docs/交付记录/EXE-001、002 historical local checkpoints'})
    row.update(harness_version=backend['harness_version'],protocol_sha256=backend['protocol_sha256'],status='actual_root_preparation_slice_validated_full_composition_pending',actual_model=backend['model'],actual_model_provider=backend['model_provider']);path.write_text(json.dumps(support,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    (dest.parent/'实施中.md').write_text('''# EXE-004 实施中：真实交付接线，不代表完整MVP

原EXE-001/002的0.167.0 CLI被本机安装更新为0.169.0。适配器先按旧pin拒绝，未发送模型；原始失败日志保留。按官方[App Server文档](https://learn.chatgpt.com/docs/app-server)核对本机generate-json-schema，显式版本allowlist只加入0.169.0，仍要求每次协议SHA、配置摘要、provider/model及实际工具表面一致，未来未知版继续拒绝。新的四类就绪探针、真实MCP抑制和四个实际隔离turn通过，私有canary泄漏/本地网络请求/原生工具均0；本机harness仍使用OpenAI外部模型，非离线推理。

新增app-runtime真实组合切片：CodexTransport→唯一MDL Policy/Budget/EgressGateway→受限ReportAST→EXE新文件与独立回读→ING实际raw/解析来源和输入证据依赖→持久受保护SavedProofRegistry→UND ToolVerified/SavedCopy/AgentAssisted。14.203秒真实Codex运行生成MD、DOCX两文件、两个稳定来源和工作事件；只有公开虚构交办，没有真实用户工作数据。

另实际SQLite/NTFS集成：十次完整交付重放仍只有两文件、三来源（含一输入）和两个保存事件；稳定created_at不会因重复核验变动。撤回输入后，派生摘录和管理的原始DOCX/MD字节均不可读，外部用户目录文件保持两份。Root结合普通生命周期门和SavedProof依赖门，不能只隐藏摘录而暴露同内容raw文件。实际物理blob清理、Root注册表生命周期钩子和完整应用清理仍待装配，不据此说全部已擦除。

R1测试：来源/工作事件/EXE产物账本均0持久行，人物目录只有既有资料所有者1行、不新增R1 Artifact实体；SavedProof无持久文件，end_run后不可取。明确授权写到外部目录的产物文件是用户请求的输出，不能当后台记忆R2保存。

任务联动使用真实TaskRepository/UND OutcomeStore（任务抽取为声明的手写契约，不是新增Qwen质量测试）：两种格式全部独立核验后，StageOnly只更新一次为AwaitingAcceptance，只有SavedCopy证据，outcome_known=false、externally_delivered=false。模型草稿/普通输出文件不能把整个对外交付任务算完成。

还未完成EXE-004整卡：自由目标的RET/当前项目/人物/术语完整实际接线、最少澄清与UI仍需完成；当前生产Root dispatcher只发实际精确证据，不完整导出ContextPackage事实/关系视图，澄清后应重建上下文，不能直接带旧版本重发。OPS-002装配能力、完整生命周期、启动/恢复、桌面/手机产品界面未完成，因此任务和MVP Goal均保持进行中。
''',encoding='utf8')
    print(json.dumps({'codex_version':backend['harness_version'],'actual_root_files':len(actual['verified_files']),'card_accepted':False}))
if __name__=='__main__':main()
