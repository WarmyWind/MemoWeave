"""Freeze the ING-008 index increment once; this does not accept the whole card."""
from pathlib import Path
from datetime import datetime
import hashlib,json,re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/ING/evidence-progress/version-index'

def main():
    if OUT.exists():raise SystemExit('Frozen increment already exists; record subsequent work separately.')
    raw=(ROOT/'.local/1115-versions-index-tests.log').read_text(encoding='utf8')
    results=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;',raw)
    assert sum(int(p) for p,_,_ in results)==20 and all(int(f)==0 for _,f,_ in results)
    clippy=(ROOT/'.local/1115-versions-index-clippy.log').read_text(encoding='utf8')
    assert 'Finished `dev` profile' in clippy and 'error:' not in clippy
    OUT.mkdir(parents=True)
    for name,text in [('tests.log',raw),('clippy.log',clippy)]:
        clean='\n'.join(line for line in text.splitlines() if not any(w in line for w in ['LNK4099','libopenssl_sys','sqlcipher_mlock','linker stdout:']))+'\n'
        (OUT/name).write_text(clean,encoding='utf8')
    files=['crates/ingestion/src/document_version_rules.rs','crates/ingestion/src/document_versions.rs','crates/ingestion/src/source_store.rs','crates/ingestion/src/source_lifecycle.rs','crates/ingestion/src/lib.rs','crates/ingestion/src/bin/ingestion-schema.rs','crates/ingestion/tests/document_versions.rs','crates/ingestion/tests/document_version_store.rs','crates/app-runtime/src/schema.rs','specs/ingestion/document-versions.schema.json','specs/ingestion/version-families.md','tools/build/record-version-index.py']
    hashes={p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in files}
    (OUT/'source-sha256.json').write_text(json.dumps(hashes,indent=2)+'\n',encoding='utf8')
    schema=json.loads((ROOT/'specs/ingestion/document-versions.schema.json').read_text(encoding='utf8'));assert schema['title']=='VersionSnapshot'
    (OUT/'schema.json').write_text(json.dumps(schema,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    metrics={'recorded_at':datetime.now().astimezone().isoformat(),'tests_passed':20,'tests_ignored':sum(int(i) for _,_,i in results),'new_rule_cases':6,'new_persistence_cases':6,'existing_lifecycle_cases':8,'actual_sqlcipher_blob_store':True,'parsed_text_and_native_metadata_are_controlled_contract_fixtures':True,'whole_card_accepted':False,'default_root_integrated':False,'actual_office_wps_tested':False,'conversation_choice_tested':False,'MVP_complete':False,'limits':['Candidates never decide adoption or merge business events.','mtime is metadata; original business occurrence remains unknown.','Core/GUI and actual parser verification remain required.']}
    (OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
    print(json.dumps({'frozen':str(OUT.relative_to(ROOT)),'passed':20,'whole_card_accepted':False}))

if __name__=='__main__':main()
