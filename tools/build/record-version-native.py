"""Freeze one real ING-008 Root/WebView increment; never accept V2/V3 by proxy."""
from pathlib import Path
from datetime import datetime
import hashlib,json,re,shutil
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/ING/evidence-progress/version-native'
def sha(p):
    h=hashlib.sha256()
    with p.open('rb') as stream:
        for block in iter(lambda:stream.read(1<<20),b''):h.update(block)
    return h.hexdigest()
def main():
    if OUT.exists():raise SystemExit('Frozen increment already exists; use a new directory for subsequent work.')
    native=json.loads((ROOT/'artifacts/desktop/document-versions-native.json').read_text(encoding='utf8'))
    actual=json.loads((ROOT/'artifacts/import/version-root.json').read_text(encoding='utf8'))
    assert len(native['checks'])==4 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert sha(ROOT/native['binary_file'])==native['binary_sha256']
    assert actual['actual_appcontainer_parser'] and actual['unique_parsed_sources']==7 and actual['cold_cached_queries']==30
    tests=(ROOT/'.local/1115-versions-root-test.log').read_text(encoding='utf8')
    assert 'test result: ok. 1 passed; 0 failed; 0 ignored' in tests
    regression=(ROOT/'.local/1115-versions-regression.log').read_text(encoding='utf8')
    outcomes=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;',regression)
    assert len(outcomes)==3 and all(int(f)==0 for _,f,_ in outcomes)
    for path in ['.local/1115-versions-ui-build.log','.local/1115-versions-native-build.log','.local/1115-versions-ui-clippy.log']:
        raw=(ROOT/path).read_text(encoding='utf8');assert ('built in' in raw or 'Finished `dev` profile' in raw) and 'error:' not in raw
    OUT.mkdir(parents=True)
    for source,dest in [('artifacts/import/version-root.json','root.json'),('artifacts/desktop/document-versions-native.json','native.json'),('artifacts/desktop/document-versions-candidates.png','candidates.png'),('artifacts/desktop/document-versions-docx.png','docx.png'),('artifacts/desktop/document-versions-native-failure.json','initial-ui-failure.json')]:
        shutil.copyfile(ROOT/source,OUT/dest)
    logs={'.local/1115-versions-root-test.log':'root-test.log','.local/1115-versions-native.log':'native-test.log','.local/1115-versions-regression.log':'regression.log','.local/1115-versions-ui-build.log':'ui-build.log','.local/1115-versions-native-build.log':'native-build.log','.local/1115-versions-ui-clippy.log':'clippy.log'}
    for source,dest in logs.items():
        raw=(ROOT/source).read_text(encoding='utf8')
        # Static toolchain missing-PDB noise does not contain test results.
        clean='\n'.join(line for line in raw.splitlines() if not any(word in line for word in ['LNK4099','libopenssl_sys','sqlcipher_mlock','linker stdout:']))+'\n'
        (OUT/dest).write_text(clean,encoding='utf8')
    files=['crates/app-runtime/src/desktop_imports.rs','crates/app-runtime/src/desktop_batch_imports.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/desktop-api/src/lib.rs','crates/app-runtime/tests/desktop_versions.rs','apps/windows/src/bridge.ts','apps/windows/src/features/import/BatchImports.tsx','apps/windows/src/features/import/DocumentVersions.tsx','apps/windows/src/features/import/import.css','evals/modules/UIW/document-versions-native.cjs','tools/build/record-version-native.py']
    (OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in files},indent=2)+'\n',encoding='utf8')
    metrics={'recorded_at':datetime.now().astimezone().isoformat(),'actual_root_tests_passed':1,'existing_root_tests_passed':sum(int(p) for p,_,_ in outcomes),'existing_root_tests_ignored':sum(int(i) for _,_,i in outcomes),'native_ui_checks_passed':4,'strict_clippy_passed':True,'binary_sha256':native['binary_sha256'],'root_query_p95_ms':actual['query_p95_ms'],'native_ipc_query_p95_ms':native['metrics']['query_p95_ms'],'samples_each':30,'sample_unique_sources':7,'authored_content':True,'actual_appcontainer_parser':True,'actual_webview_com':True,'actual_office_wps_editor':False,'conversation_choice_complete':False,'whole_card_accepted':False,'MVP_complete':False,'limits':['Small authored corpus; not a large-library or inference performance claim.','DOCX fixture tests actual parsing, not vendor-editor history extraction.','Single seed has four direct edges; five seeds compare all ten pairs.','Initial accessibility label timeout retained; explicit label fixed and fresh binary passed.']}
    (OUT/'metrics.json').write_text(json.dumps(metrics,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps(metrics))
if __name__=='__main__':main()
