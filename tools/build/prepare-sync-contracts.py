"""Freeze Rust-exported SYN schema, generate matching Kotlin DTOs and explicit wire truth."""
from pathlib import Path
import copy,importlib.util,json
ROOT=Path(__file__).resolve().parents[2]
def main():
    raw=(ROOT/'.local/sync-contract-schema.log').read_text(encoding='utf8',errors='replace')
    schema=json.loads(raw[raw.index('{'):])
    dest=ROOT/'specs/sync';dest.mkdir(parents=True,exist_ok=True)
    (dest/'messages.schema.json').write_text(json.dumps(schema,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    spec=importlib.util.spec_from_file_location('common_codegen',ROOT/'tools/contracts/generate.py');gen=importlib.util.module_from_spec(spec);spec.loader.exec_module(gen)
    def klass(name,s,base=None):
        if 'oneOf' in s:
            lines=['@Serializable',f'sealed class {name} {{']
            for variant in s['oneOf']:
                tag=variant['properties']['kind']['enum'][0];body={**variant,'properties':{k:v for k,v in variant['properties'].items() if k!='kind'},'required':[k for k in variant.get('required',[]) if k!='kind']}
                lines+=['    @SerialName('+json.dumps(tag)+')']+['    '+v for v in klass(gen.title(tag),body,name)]
            return lines+['}']
        if s.get('type')=='object' and not s.get('properties'):
            return ['@Serializable',f'data object {name}'+(f' : {base}()' if base else '')]
        return gen.kotlin_class(name,s,base)
    common=json.loads((ROOT/'specs/common/events.schema.json').read_text(encoding='utf8'))['definitions']
    lines=['// Generated from actual Rust SYN schema; do not edit.','@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)','package memoweave.syncwire','import kotlinx.serialization.Serializable','import kotlinx.serialization.SerialName','import kotlinx.serialization.EncodeDefault','import kotlinx.serialization.json.*','import memoweave.contracts.*','']
    for name,s in {**schema['definitions'],'SyncMessage':schema}.items():
        if name not in common:
            for line in klass(name,s):
                if 'val ' in line and ' = null' in line and not ((name=='SourceManifest' and 'audio_layout' in line) or 'known_storage_receipt' in line or 'receiver_monotonic' in line or any(tok in line for tok in ('reference_date','action_summary','preview','due_display','status_hint','summary','profile_id','month','date','query','archive_mode','project_id','role','project_label','todo_status','item_id','snapshot'))):
                    line=line.replace('val ','@EncodeDefault(EncodeDefault.Mode.ALWAYS) val ')
                lines.append(line)
            lines.append('')
    kt=dest/'kotlin';kt.mkdir(parents=True,exist_ok=True);(kt/'SyncMessages.kt').write_text('\n'.join(lines),encoding='utf8')
    # Copy only the existing schema interpreter, extend its owned SYN copy for
    # strict properties/items. FND source and common compatibility stay intact.
    source=(ROOT/'evals/contracts/kotlin/src/main/kotlin/Main.kt').read_text(encoding='utf8').split('fun at(')[0]
    source=source.replace('import memoweave.contracts.EventEnvelope\n','').replace('import java.io.File\n','').replace('CommonValidator','WireSchemaValidator')
    source=source.replace('if (value is JsonObject) {','''if (value is JsonArray) {
            s["minItems"]?.jsonPrimitive?.int?.let { if (value.size < it) fail("too few items") }
            s["maxItems"]?.jsonPrimitive?.int?.let { if (value.size > it) fail("too many items") }
            s["items"]?.jsonObject?.let { item -> value.forEachIndexed { i, v -> result += errors(v,item,"$path[$i]") } }
        }
        if (value is JsonObject) {
            if (s["additionalProperties"] == JsonPrimitive(false)) {
                val known=s["properties"]?.jsonObject?.keys ?: emptySet()
                if (value.keys.any { it !in known }) fail("unknown property")
            }''')
    (kt/'SchemaValidator.kt').write_text('package memoweave.syncwire\n'+source,encoding='utf8')
    a='11111111-1111-4111-8111-111111111111';b='22222222-2222-4222-8222-222222222222';uid='33333333-3333-4333-8333-333333333333';sha='a'*64
    source={'device_id':a,'stream_id':uid,'sequence':7};tm={'utc':'2026-11-14T02:00:00Z','original_timezone':'Asia/Shanghai','uncertainty_ms':0};control={'version':1,'epochs':{'policy':1,'deletion':1}}
    day={'date':'2026-11-14','timezone':'Asia/Shanghai'}
    temporal={'occurred':{'kind':'known','at':tm},'captured_at':tm,'received_at':tm,'recorded_at':tm}
    manifest={'source':source,'kind':'microphone','time':temporal,'use_scope':{'kind':'long_term'},'control':control,'mime_type':'audio/wav','total_bytes':262145,'content_sha256':sha,'chunks':[{'index':0,'bytes':262144,'sha256':sha},{'index':1,'bytes':1,'sha256':sha}]}
    frame=lambda body,device=a:{'schema_version':1,'message_id':uid,'session_id':uid,'device_id':device,'required_features':['source-manifest-v1','control-before-content-v1','durable-receipts-v1'],'body':body}
    receipt=lambda r: {'kind':'receipt','receipt':{'source':source,'manifest_sha256':sha,'receipt':r}}
    bodies=[('hello',{'kind':'hello','identity':{'device_id':a,'role':'phone','certificate_sha256':sha},'boot_id':uid,'control':control}),
      ('controls',{'kind':'control_snapshot','control':control,'sources':[{'source_id':'phone/microphone','desired':'paused','active_until':None}],'purges':[{'operation_id':uid,'scope':'binary_only','sources':[source]}]}),
      ('control-applied',{'kind':'control_applied','control':control,'boot_id':uid,'positions':[{'source_id':'phone/microphone','observed':'paused','stopped_at':{'device_id':a,'boot_id':uid,'elapsed_ms':1234},'last_source':source}],'purge_receipts':[uid]}),
      ('manifest',{'kind':'manifest','manifest':manifest}),('missing',{'kind':'missing_chunks','source':source,'manifest_sha256':sha,'indices':[1]}),
      ('chunk',{'kind':'chunk','source':source,'manifest_sha256':sha,'index':1,'bytes':1,'sha256':sha}),
      ('phone-saved',receipt({'kind':'saved_on_phone'})),('primary-stored',receipt({'kind':'stored_on_primary','storage_receipt':uid})),
      ('memory-processed',receipt({'kind':'processed_at_memory_seq','storage_receipt':uid,'memory_seq':42})),
      ('clock-probe',{'kind':'clock_probe','probe_id':uid,'sender_time':tm,'sender_boot':uid}),
      ('clock-reply',{'kind':'clock_reply','probe_id':uid,'sender_time':tm,'receiver_received':tm,'receiver_sent':tm,'receiver_boot':uid}),
      ('work-query',{'kind':'work_query','request_id':uid,'sources':[source]}),
      ('work-snapshot',{'kind':'work_snapshot','request_id':uid,'control':control,'memory_seq':42,'as_of':tm,
        'readable_until':{**tm,'utc':'2026-11-21T02:00:00Z'},'truncated':False,'tasks':[
            {'revision':{'entity_id':a,'revision_id':uid,'number':2},'title':'确认周会记录','state':'pending','sources':[source]}]}),
      ('work-empty',{'kind':'work_snapshot','request_id':uid,'control':control,'memory_seq':0,'as_of':tm,
        'readable_until':None,'truncated':False,'tasks':[]}),
      ('timeline-query',{'kind':'timeline_query','request_id':uid,'day':day}),
      ('timeline-snapshot',{'kind':'timeline_snapshot','request_id':uid,'day':day,'control':control,
        'memory_seq':42,'as_of':tm,'readable_until':{**tm,'utc':'2026-11-21T02:00:00Z'},'truncated':False,
        'events':[{'id':a,'occurred':{'kind':'known','at':tm},'stage':'saved_copy'}]}),
      ('timeline-empty',{'kind':'timeline_snapshot','request_id':uid,'day':day,'control':control,
        'memory_seq':0,'as_of':tm,'readable_until':None,'truncated':False,'events':[]})]
    rows=[{'id':name,'valid':True,'message':copy.deepcopy(frame(body,b if name in [
        'controls','primary-stored','memory-processed','work-snapshot','work-empty','timeline-snapshot','timeline-empty'
    ] else a))} for name,body in bodies]
    for row in rows:
        if row['id'].startswith('work-'):
            row['message']['required_features'].append('work-view-v1')
        if row['id'].startswith('timeline-'):
            row['message']['required_features'].append('timeline-view-v1')
    valid=len(rows)
    def bad(name,index,mutate):
        m=json.loads(json.dumps(rows[index]['message']));mutate(m);rows.append({'id':name,'valid':False,'message':m})
    bad('old-version',0,lambda m:m.update(schema_version=0));bad('future-version',0,lambda m:m.update(schema_version=2))
    bad('unknown-required-feature',0,lambda m:m['required_features'].append('skip-control-v99'))
    bad('unknown-required-action',0,lambda m:m['body'].update(kind='ignore_deletions'))
    bad('unknown-envelope-field',0,lambda m:m.update(path='main.db'))
    bad('unknown-control-field',1,lambda m:m['body'].update(skip_deletion=True))
    bad('manifest-wrong-device',3,lambda m:m.update(device_id=b))
    bad('chunk-geometry',3,lambda m:m['body']['manifest']['chunks'][0].update(bytes=262143))
    bad('unsafe-source-sequence',3,lambda m:m['body']['manifest']['source'].update(sequence=9007199254740992))
    bad('processed-zero-seq',8,lambda m:m['body']['receipt']['receipt'].update(memory_seq=0))
    bad('missing-control',0,lambda m:m['body'].pop('control'))
    bad('clock-reversed',10,lambda m:m['body']['receiver_sent'].update(utc='2026-11-13T00:00:00Z'))
    bad('paused-without-stop-position',2,lambda m:m['body']['positions'][0].update(stopped_at=None))
    bad('zero-control-version',1,lambda m:m['body']['control'].update(version=0))
    bad('duplicate-missing-index',4,lambda m:m['body'].update(indices=[1,1]))
    bad('oversize-chunk',5,lambda m:m['body'].update(bytes=262145))
    bad('phone-cannot-forge-trusted-user-correction',3,lambda m:m['body']['manifest'].update(kind='user_correction'))
    bad('work-query-missing-feature',11,lambda m:m['required_features'].remove('work-view-v1'))
    bad('work-query-wrong-device',11,lambda m:m.update(device_id=b))
    bad('work-query-duplicate-source',11,lambda m:m['body']['sources'].append(source))
    bad('work-snapshot-no-expiry',12,lambda m:m['body'].update(readable_until=None))
    bad('work-snapshot-expired-on-send',12,lambda m:m['body'].update(readable_until=tm))
    bad('work-snapshot-zero-seq',12,lambda m:m['body'].update(memory_seq=0))
    bad('work-snapshot-bad-title',12,lambda m:m['body']['tasks'][0].update(title='Unsafe\nTitle'))
    bad('work-snapshot-duplicate-task',12,lambda m:m['body']['tasks'].append(m['body']['tasks'][0]))
    bad('timeline-query-missing-feature',14,lambda m:m['required_features'].remove('timeline-view-v1'))
    bad('timeline-invalid-date',14,lambda m:m['body']['day'].update(date='2026-02-29'))
    bad('timeline-invalid-zone',14,lambda m:m['body']['day'].update(timezone='Invalid/Office'))
    bad('timeline-private-field',15,lambda m:m['body']['events'][0].update(path='private.docx'))
    bad('timeline-unknown-time',15,lambda m:m['body']['events'][0].update(occurred={'kind':'unknown','reason':'not_provided'}))
    bad('timeline-duplicate-event',15,lambda m:m['body']['events'].append(m['body']['events'][0]))
    bad('timeline-missing-expiry',15,lambda m:m['body'].update(readable_until=None))
    bad('timeline-zero-seq',15,lambda m:m['body'].update(memory_seq=0))
    (dest/'wire-fixtures.json').write_text(json.dumps(rows,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps({'schema':'SyncMessage','kotlin_generated':True,'wire_truth_messages':len(rows),'valid':valid,'invalid':len(rows)-valid}))
if __name__=='__main__':main()
