"""Archive RET-002 real SQLCipher and pinned public-document evidence."""
import hashlib
import json
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]

def filtered(name):
    return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'

def main():
    tests=filtered('workspace-fulltext-tests.log');lint=filtered('ret-clippy.log');public=filtered('fulltext-public-test.log')
    assert 'Doc-tests memoweave_understanding' in tests and 'test result: FAILED' not in tests and 'error:' not in tests
    assert 'error:' not in lint and 'Finished' in lint
    assert 'test result: ok. 1 passed;' in public
    path=ROOT/'artifacts/retrieval/fulltext-public-results.json'
    report=json.loads(path.read_text(encoding='utf8'))
    assert report['correct_at_20']==report['queries']==30 and report['revoked_leaks']==0
    dest=ROOT/'docs/交付记录/RET-002'; evidence=dest/'evidence';evidence.mkdir(parents=True,exist_ok=True)
    for name,body in [('workspace-tests.log',tests),('workspace-clippy.log',lint),('public-replay-test.log',public)]:
        (evidence/name).write_text(body,encoding='utf8')
    (evidence/'public-results.json').write_bytes(path.read_bytes())
    manifest=ROOT/'artifacts/retrieval/fulltext-public-input.json'
    (evidence/'provenance.json').write_text(json.dumps({'input_sha256':hashlib.sha256(manifest.read_bytes()).hexdigest(),
        'source_lock':'evals/fixtures/public/sources.lock.json','source_lock_sha256':hashlib.sha256((ROOT/'evals/fixtures/public/sources.lock.json').read_bytes()).hexdigest(),
        'implementation':'evals/modules/RET/fulltext_public.py','raw_data_tracked':False},indent=2)+'\n',encoding='utf8')
    (dest/'交付记录.md').write_text(f'''# RET-002 中文全文、短词和来源拒读

本卡模块实现与验证完成；不是整个系统已可用或生命周期物理清理已完成。实现及自审为 Codex。规范：[全文检索](../../../specs/retrieval/fulltext.md)。

V1：三个虚构项目×10词共30问，含中文双字/单字、英文缩写、v2、C++、WiFi，均命中对应项目且原文 scalar 锚点可由 ING 回查。额外505条跨项目命中不会挤掉目标项目；项目目录合并后旧/新ID均按当前目录检索。长资料由调用方分片，单片上限4096 scalar；不靠静默截断。

V2：用户引号、OR/NEAR/列过滤/括号/SQL片段作为词项数据，FTS表达式仅由固定语法与编码词项生成，参数绑定。实际部署 SQLCipher 支持 contentless-delete FTS5 的写入/MATCH/删除。只为内部只读 data_version PRAGMA 开例外，赋值/其他PRAGMA/跨模块写入仍拒绝；另验证 guard 的外部已提交依赖读取。

V3：索引不清理时撤权、来源文本修订均不返回旧引文；索引最后提交门禁拒绝则四张RET表均为空，序列化最后撤权拒绝交接；RunOnly索引和回执不写SQL，结束后不可读。十次精确重投回原修订，同操作ID改项目拒绝。7项全文默认测试、1项FTS实际存储测试、既有契约/存储测试及工作区all-features/严格Clippy通过。public测试显式单独执行，不把默认ignored当通过。

真实公开资料：固定 MIT 版本的30份 PowerToys/Terminal 工程文档，原文总计{report['source_chars']} scalar，247片；30个开发用已知文档词法查找全部Recall@20命中，三个回合共90次，原文窗口/项目逐项核对。原始事件时间未知，导入日期与仿真时间分开；不是自然中文语义相关性或独立人工标注。

本机Rust debug、热SQLCipher小库：导入30份P50 {report['import']['p50_ms']:.2f} ms/P95 {report['import']['p95_ms']:.2f} ms；索引247片P50 {report['index']['p50_ms']:.2f} ms/P95 {report['index']['p95_ms']:.2f} ms；90次含序列化/最终门禁查询P50 {report['serialized_query']['p50_ms']:.2f} ms/P95 {report['serialized_query']['p95_ms']:.2f} ms，最长{report['serialized_query']['max_ms']:.2f} ms。此成绩不含模型推理，不代表十万向量/180天记忆/整机资源门禁；词项索引空间和全系统峰值内存仍由后续规模测试记录。

FTS删除可能留下合并前墓碑，LIF仍须物理清理索引/WAL/备份；Root仍须注入实际策略/Job门禁及生命周期失效。SQLCipher并发测试日志有Windows VirtualLock额度不足提示，不宣称所有进程内页均锁定。证据完整日志保留.local；归档仅过滤冗长上游OpenSSL缺PDB的LNK4099行。MVP Goal保持active。
''',encoding='utf8')
    print(json.dumps({'card':'RET-002','public_documents':30,'known_document_queries':30,'mvp_complete':False}))

if __name__=='__main__':main()
