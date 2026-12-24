"""Archive RPT-003 provider integration, source downgrade and regression evidence."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parents[2]
def filtered(name):
    return '\n'.join(l for l in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in l and 'linker stdout:' not in l)+'\n'
def main():
    names=['report-facts-tests.log','report-facts-workspace.log','report-facts-clippy.log']
    logs={name:filtered(name) for name in names}
    for name,body in logs.items():
        assert 'error:' not in body and 'test result: FAILED' not in body,name
        assert 'Finished' in body,name
    assert 'REPORT_TRUTH projects=3 days=30 specs=12 coverage=1.0 binding=1.0 claims=255 false_personal_completion=0' in logs[names[0]]
    assert 'REPORT_AUDIO physically_expired=true text_retained=true false_media_links=0 revoked_old_report=true' in logs[names[0]]
    assert 'test three_projects_thirty_days_twelve_specs_reconcile_actual_provider_sets_and_all_claims ... ok' in logs[names[1]]
    assert 'Doc-tests memoweave_understanding' in logs[names[1]]
    data=json.loads((ROOT/'artifacts/reporting/fact-replay.json').read_text(encoding='utf8'))
    assert len(data['specs'])==12 and all(x['truth_count']==x['returned_count'] for x in data['specs'])
    dest=ROOT/'docs/交付记录/RPT-003'; ev=dest/'evidence';ev.mkdir(parents=True,exist_ok=True)
    for name,body in logs.items():(ev/name).write_text(body,encoding='utf8')
    (ev/'fact-replay.json').write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    paths=['crates/reporting/src/fact_sheet.rs','crates/reporting/src/claim_verifier.rs','crates/reporting/src/generation.rs','crates/reporting/tests/fact_generation.rs','evals/fixtures/lighthouse/work-events.json','evals/fixtures/lighthouse/report-specs.json']
    (ev/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text('''# RPT-003 完整期间底稿与事实核对

模块实现、真实ING/UND/RET/SQLCipher提供方集成及全工作区回归通过。实施/逐条自审：Codex；没有外部独立人工复核，也没有把模型自评分当验收。规范见[事实底稿接口](../../../specs/reporting/fact-sheet.md)。Goal仍active，完整应用和自然工作场景质量尚待后续卡。

V1：既有三项目、30天、100条明确编写的工作真值与12个期间/项目/知识截点规格进入真实提供方，返回ID集合与独立过滤的真值逐项相等。共255条报告陈述逐项核对：应有可读事实覆盖255/255、来源绑定255/255。不可读来源在独立缺口中披露，不能充作已支持事实。仿真交付/验收回执属于显式受控测试输入，未实际发送或验收，不宣称真实工具交付质量；已有EXE/UND原生文件回执验证仍独立保留。

V2：暂停草稿、团队未提交与11月上线负例保持各自阶段/期间；篡改完成、金额、日期、个人贡献、删除不确定性、删除依据、计划漏项/重复ID均拒绝。Reported不提升为完成；统计仅为“条记录”，操作数是不可变事件ID，不冒称事项完成数。12规格严重贡献错归和虚构个人完成均0。使用者自由编辑的正文不能继承此确定性核验结果。

V3：实际加密Blob保留调度并到期执行物理清理，合法转录仍可读，旧底稿因可用性改变失效，新报告来源明确原音不可用/图像不可用；没有虚假播放入口。唯一文字来源随后删除，当前底稿读取和生成拒绝。这里音频输入为规则夹具，未将它冒称真实麦克风/ASR测试。

新增3项提供方集成测试；RPT原有契约3项、渲染2项及全工作区all-features测试通过；严格Clippy、模块边界、三语言公共契约及夹具重建校验通过。RPT新增ING/POL公开接口消费，启用既有MEM依赖，未跨表读写。ReportAST和旧FactSheet保持兼容。受约束ReportPlan只安排已核验事实，不声称完成自由LLM写作质量或Root应用接线。完整日志在.local，归档仅过滤上游OpenSSL PDB长警告。
''',encoding='utf8')
    out=ROOT/'evals/modules/RPT/fact-generation.md';out.parent.mkdir(parents=True,exist_ok=True)
    out.write_text('# 报告事实生成回归\n\n运行 `cargo test -p memoweave-reporting -- --nocapture`。三项目30天12规格返回集合与真值相等，255条来源绑定完整；编写真值和受控回执不是自然场景模型成绩。到期原件实际物理清理、文字保留、来源删除后拒绝均在真实加密存储提供方执行。完整交付与限制见[记录](../../../docs/交付记录/RPT-003/交付记录.md)。\n',encoding='utf8')
    print(json.dumps({'card':'RPT-003','specs':12,'claims':255,'mvp_complete':False}))
if __name__=='__main__':main()
