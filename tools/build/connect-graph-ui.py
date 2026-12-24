"""Apply the narrowly scoped 1115 desktop entry points once."""
from pathlib import Path
import json
ROOT=Path(__file__).resolve().parents[2]
p=ROOT/'apps/windows/src/bridge.ts'
s=p.read_text(encoding='utf8')
if 'type GraphAction=' not in s:
    s=s.replace('export type Action=','export type Action=GraphAction|',1).replace('export type View=','export type View=GraphView|',1)
    s+='''
export interface GraphNode {id:string;kind:string;label:string;entity:string|null;source:ImportAdoption['source']|null;revision:ImportAdoption['revision']|null;time_label:string|null;availability:string}
export interface MemoryGraph {epochs:{policy:number;deletion:number};center:string|null;nodes:GraphNode[];edges:{from:string;to:string;relation:string;evidence_key:string;status:string}[];truncated:boolean;next:string|null}
export interface Notice {id:string;task:string;attempt:number;sequence:number;category:string;state:string;title:string;completed:number|null;total:number|null;action:string|null;read:boolean;dismissed:boolean}
export interface NoticeSnapshot {revision:number;unread:number;omitted:number;items:Notice[]}
type GraphAction={kind:'get_memory_graph';event:string|null;after:string|null}|{kind:'get_notifications'}|{kind:'acknowledge_notification';id:string;dismiss:boolean};
type GraphView={kind:'memory_graph';graph:MemoryGraph}|{kind:'notifications';snapshot:NoticeSnapshot};
'''
    p.write_text(s,encoding='utf8')
p=ROOT/'apps/windows/src/main.tsx';s=p.read_text(encoding='utf8')
if "from './features/graph/MemoryGraphPane'" not in s:
    s="import {MemoryGraphPane} from './features/graph/MemoryGraphPane';\nimport {NotificationCenter} from './features/notifications/NotificationCenter';\n"+s
    s=s.replace("useState<'timeline'|'chat'>", "useState<'timeline'|'chat'|'graph'>")
    s=s.replace(" const [settingsRevision", " const [graphTarget,setGraphTarget]=useState<string|null>(null),[observationTarget,setObservationTarget]=useState<string|null>(null);\n const [settingsRevision",1)
    s=s.replace(' return <svg viewBox=', ' paths.graph=<><path d="M3 7c6-7 12 17 18 10M3 17C9 24 15 0 21 7M7 3v18M17 3v18"/><circle cx="7" cy="7" r="2"/><circle cx="17" cy="17" r="2"/></>;\n return <svg viewBox=',1)
    s=s.replace("(['timeline','chat'] as const)","(['timeline','chat','graph'] as const)")
    s=s.replace("p==='timeline'?'时间线':'对话'", "p==='timeline'?'时间线':p==='chat'?'对话':'图谱'")
    s=s.replace(':<h1>对话</h1>', ":<h1>{page==='graph'?'图谱':'对话'}</h1>")
    s=s.replace('<ObservationPane connected=', '<ObservationPane initialEpisode={observationTarget} connected=')
    s=s.replace('<button className="chat-reference-action"', '<button className="chat-reference-action" onClick={()=>{rememberTimeline();setGraphTarget(selected.id);setPage(\'graph\')}}>在图谱中查看</button><button className="chat-reference-action"',1)
    s=s.replace('   <ChatPane active=', '''   {!settings&&page==='graph'&&<MemoryGraphPane connected={!!status?.core_ready&&status.mode==='local'&&memoryReady} eventId={graphTarget} refreshRevision={settingsRevision} onClear={()=>setGraphTarget(null)} onEvent={id=>{setTarget(id);setPage('timeline')}} onObservation={id=>{setObservationTarget(id);setObservationsOpen(true);setTasksOpen(false);setPage('timeline')}}/>}
   <ChatPane active=''',1)
    s=s.replace('   <div className="source-controls"', '   <footer className="desktop-statusbar"><div className="source-controls"',1)
    s=s.replace('  </main>', '''   <NotificationCenter connected={!!status?.core_ready&&status.mode==='local'} onAction={action=>{rememberTimeline();if(action==='open_conversation'){setPage('chat');setSettings(false)}else if(action==='open_tasks'){setPage('timeline');setSettings(false);setTasksOpen(true);setObservationsOpen(false)}else setSettings(true)}}/></footer>
  </main>''',1)
    p.write_text(s,encoding='utf8')
p=ROOT/'apps/windows/src/features/timeline/ObservationPane.tsx';s=p.read_text(encoding='utf8')
if 'initialEpisode' not in s:
    s=s.replace('connected,refreshRevision=0}', 'connected,refreshRevision=0,initialEpisode=null}').replace('refreshRevision?:number}', 'refreshRevision?:number;initialEpisode?:string|null}')
    s=s.replace('selected.current=null;', 'selected.current=initialEpisode;')
    s=s.replace('[connected,refreshRevision,after,refresh]', '[connected,refreshRevision,after,refresh,initialEpisode]')
    p.write_text(s,encoding='utf8')
p=ROOT/'specs/desktop-ui/ipc-allowlist.json';v=json.loads(p.read_text(encoding='utf8'))
v['requests']=list(dict.fromkeys(v['requests']+['get_memory_graph','get_notifications','acknowledge_notification']))
p.write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
