import {useEffect,useState} from 'react';
import {request,type ImportAdoption,type VersionSnapshot} from '../../bridge';
const key=(s:ImportAdoption['source'])=>`${s.device_id}:${s.stream_id}:${s.sequence}`;
const kinds:Record<string,string>={identical_bytes:'相同字节副本',same_readable_text:'可读文字相同',possible_version:'可能是不同版本',possibly_related:'可能相关，关系待核对'};
const strengths:Record<string,string>={direct_equality:'直接相等的依据',strong_candidate:'候选证据较强',tentative:'候选证据有限'};
const reasons:Record<string,string>={byte_hash_equal:'文件字节相同',readable_text_equal:'可读文字相同',matching_name:'名称相符',explicit_filename_version:'文件名含版本标记',sampled_content_overlap:'采样内容接近',different_directories:'位于不同目录',partial_text:'文字未完整覆盖'};
export function DocumentVersions({source,onClose}:{source:ImportAdoption['source'];onClose:()=>void}){
 const [snapshot,setSnapshot]=useState<VersionSnapshot|null>(null),[error,setError]=useState(''),[sort,setSort]=useState('version');
 const sourceKey=key(source);
 useEffect(()=>{let live=true,inFlight=false;setSnapshot(null);setError('');async function read(){if(inFlight)return;inFlight=true;try{const v=await request({kind:'get_document_versions',sources:[source]});if(live&&v.kind==='document_versions'){setSnapshot(v.snapshot);setError('')}}catch(e){if(live){setSnapshot(null);setError((e as Error).message)}}finally{inFlight=false}}void read();const timer=setInterval(()=>void read(),3000);return()=>{live=false;clearInterval(timer)}},[sourceKey]);
 const members=[...(snapshot?.members||[])].sort((a,b)=>{
  if(sort==='modified')return(a.modified_at?Date.parse(a.modified_at.utc):Infinity)-(b.modified_at?Date.parse(b.modified_at.utc):Infinity)||a.name.localeCompare(b.name);
  if(sort==='version'){const x=a.filename_version?.ordinal,y=b.filename_version?.ordinal;if(x&&!y)return-1;if(y&&!x)return 1;if(x&&y){for(let i=0;i<Math.max(x.length,y.length);i++){const n=(x[i]??-1)-(y[i]??-1);if(n)return n;}}}
  return a.name.localeCompare(b.name);
 });
 const names=new Map(members.map(m=>[key(m.source),m.name]));
 return <section className="document-versions" aria-label="版本与副本线索"><div className="import-actions"><h4>版本与副本线索</h4><button onClick={onClose}>关闭版本线索</button></div>
  <p>这些线索不代表最终采用。文件修改时间不是业务发生时间；需要用于当前工作且存在冲突时，再选择采用哪份。</p>
  {error&&<p role="alert">{error}</p>}{!snapshot&&!error&&<p role="status">正在核对当前可读资料…</p>}
  {snapshot&&<><label>排序依据<select aria-label="排序依据" value={sort} onChange={e=>setSort(e.target.value)}><option value="version">文件名中的版本序号</option><option value="modified">文件修改时间</option><option value="name">文件名称</option></select></label>
   {!snapshot.complete&&<p role="status">部分资料尚未建立线索或超出本次比较范围，结果不完整。</p>}
   {!snapshot.relations.length&&<p>当前没有足够依据关联其他版本。</p>}
   <ol>{members.map(m=><li key={key(m.source)}><strong>{m.name}</strong><p>文件修改时间：{m.modified_at?new Date(m.modified_at.utc).toLocaleString():'未知'}</p>{m.filename_version&&<p>文件名标记：{m.filename_version.literal}{m.filename_version.stated_stage&&'（文件名声明，未确认采用）'}</p>}<p className="muted">包内历史版本：未知{!m.text_complete?' · 文字比较未完整覆盖':''}</p></li>)}</ol>
   {!!snapshot.relations.length&&<ul className="version-relations">{snapshot.relations.map(r=><li key={key(r.left)+key(r.right)}><strong>{names.get(key(r.left))} ↔ {names.get(key(r.right))}</strong><p>{kinds[r.kind]} · {strengths[r.strength]}</p><p className="muted">{r.reasons.map(reason=>reasons[reason]||'其他线索').join('；')}</p></li>)}</ul>}
  </>}
 </section>;
}
