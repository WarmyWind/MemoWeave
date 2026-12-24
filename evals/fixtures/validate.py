"""Independent consistency audit for authored truth, not a functionality score."""
import hashlib
import json
from pathlib import Path
import generate

HERE=Path(__file__).resolve().parent
def read(name):return json.loads((HERE/name).read_text(encoding='utf8'))
def key(ref):return f"{ref['device_id']}:{ref['stream_id']}:{ref['sequence']}"
def main():
 first=generate.outputs();second=generate.outputs();assert first==second
 for path,expected in first.items():assert path.read_text(encoding='utf8')==expected
 manifest=read('manifest.json')
 for name,expected in manifest['files'].items():assert hashlib.sha256((HERE/name).read_bytes()).hexdigest()==expected
 sources=read('lighthouse/sources.json');catalog={key(s['source']):s for s in sources};assert len(catalog)==len(sources)
 projects={p['id'] for p in read('lighthouse/projects.json')};people={p['id'] for p in read('lighthouse/people.json')};assert len(projects)==3
 assignments=read('lighthouse/assignments.json');events=read('lighthouse/work-events.json');cases=read('lighthouse/scenario-cases.json');reports=read('lighthouse/report-specs.json')
 for row in assignments+events+cases:
  assert key(row['source']) in catalog
  assert row['project_id'] in projects if 'project_id' in row else row['expected']['project_id'] in projects
 for row in assignments:
  assert row['expected']['assignee'] in people|{'unknown'}
  assert not row['expected']['auto_complete']
  assert row['context']['speaker_id'] in people and row['context']['listener_id'] in people
  if 'existing_task' in row['context']:assert key(row['context']['existing_task']['source']) in catalog
  if row['expected']['deadline_semantics']=='unknown_origin':assert row['occurred_at'] is None
 assert len(assignments)>=240 and len({r['text'] for r in assignments})==len(assignments)
 assert sum(r['annotation_origin']=='engineer_authored_individual_case' for r in assignments)==40
 all_groups={e['duplicate_group'] for e in events}
 report_inputs=set()
 for row in reports:
  expectation=row['expected'];personal=set(expectation['personal_delivered_source_groups']);not_personal=set(expectation['must_not_count_as_personal_complete']);run_only=set(expectation['must_exclude_run_only'])
  assert not personal&not_personal and not personal&run_only
  for field in ('personal_delivered_source_groups','must_not_count_as_personal_complete','must_exclude_run_only','unavailable_source_groups','not_yet_known_source_groups'):assert set(expectation[field])<=all_groups
  report_inputs.add((row['project_id'],row['period']['utc_start'],row['period']['utc_end'],row['as_of']))
  assert expectation['coverage']=='partial_observations_only'
 assert len(reports)==len(report_inputs)==12
 assert reports[-1]['expected']['empty_period'] and not reports[-1]['expected']['personal_delivered_source_groups']
 assert not reports[0]['expected']['not_yet_known_source_groups'] and reports[1]['expected']['not_yet_known_source_groups']
 counts={kind:sum(r['kind']==kind for r in cases) for kind in ('lifecycle','execution','procedure','import')}
 assert counts=={'lifecycle':30,'execution':12,'procedure':6,'import':24}
 assert all(r['fixture_status']=='specification_only_execution_pending' for r in cases)
 assert all(r['byte_fixture_status']=='pending_ING_004_builder' for r in cases if r['kind']=='import')
 real=read('lighthouse/required-real-capture.json');assert all(r['status']=='required_real_capture' for r in real)
 inventory=read('public/inventory-all.json');assets={r['id']:r for r in inventory['assets']}
 replay=read('lighthouse/public-replay.json')
 for row in replay:
  assert row['source_id'] in assets and row['source_sha256']==assets[row['source_id']]['sha256']
  assert row['simulation_override'] and row['association_is_fictional'] and row['ground_truth_work_contribution']=='unknown'
  assert row['original_occurred_at']==assets[row['source_id']].get('original_occurred_at')
 result={'dataset_version':manifest['version'],'generated_files':len(first),'deterministic':True,'source_records':len(catalog),'dangling_references':0,'assignment_cases':len(assignments),'individually_authored':40,'logical_work_events':len(events),'date_cases':len(read('lighthouse/date-cases.json')),'distinct_report_specs':len(reports),'scenario_specs':counts,'public_time_replays':len(replay),'real_capture_requirements':len(real),'status':'fixture_contract_consistent_not_functionality_pass','independent_human_review':'pending'}
 dest=HERE.parents[1]/'artifacts/fixtures/consistency.json';dest.parent.mkdir(parents=True,exist_ok=True);dest.write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n',encoding='utf8');print(json.dumps(result,ensure_ascii=False))
if __name__=='__main__':main()
