import {useEffect,useState} from 'react';
import {request,type OwnerProfile} from '../../bridge';
export function OwnerProfilePane({connected,refreshRevision=0,onChanged}:{connected:boolean;refreshRevision?:number;onChanged:()=>Promise<void>}){
 const [profile,setProfile]=useState<OwnerProfile|null>(null),[name,setName]=useState(''),[busy,setBusy]=useState(false),[error,setError]=useState(''),[saved,setSaved]=useState(false);
 useEffect(()=>{let active=true;setProfile(null);setName('');if(connected)request({kind:'get_owner_profile'}).then(v=>{if(active&&v.kind==='owner_profile'){setProfile(v.profile);setName(v.profile.display_name??'');if(!v.profile.editable)setSaved(false)}}).catch(e=>active&&setError(e.message));return()=>{active=false}},[connected,refreshRevision]);
 async function save(){if(!profile?.editable||busy)return;setBusy(true);setError('');setSaved(false);try{
  const view=await request({kind:'set_owner_profile',display_name:name,expected_revision:profile.revision,expected_policy:profile.policy_revision});if(view.kind!=='owner_profile')throw Error('称呼保存回执无法核对。');setProfile(view.profile);setName(view.profile.display_name??'');await onChanged();setSaved(true);
 }catch(e){setError((e as Error).message);const v=await request({kind:'get_owner_profile'}).catch(()=>null);if(v?.kind==='owner_profile'){setProfile(v.profile);if(!v.profile.editable)setName('')}}finally{setBusy(false)}}
 return <section className="owner-profile" aria-labelledby="owner-profile-title">
  <div className="settings-card-head"><div><h2 id="owner-profile-title">你的称呼</h2><p>用于区分工作记录、交办与摘要中的自己与他人；说话人仍需单独确认。</p></div></div>
  <div className="settings-group-card">
   <div className="setting-row-block">
    <div>
     <strong>常用称呼</strong>
     <small>{!profile?.editable?'开启工作记忆后可设置，资料保存在本机加密目录。':'保存在本机加密目录，修改后即时生效。'}</small>
    </div>
    <form className="settings-inline-input" onSubmit={e=>{e.preventDefault();void save()}}>
     <input id="owner-display-name" aria-label="你希望织记怎样称呼你" placeholder="输入常用称呼" autoComplete="off" value={name} maxLength={160} disabled={!connected||!profile?.editable||busy} onChange={e=>{setName(e.target.value);setSaved(false)}}/>
     <button type="submit" className="btn-primary" disabled={!connected||!profile?.editable||busy||!name.trim()||[...name].length>80||name.trim()===profile.display_name}>{busy?'保存中':'保存'}</button>
    </form>
   </div>
  </div>
  {saved&&<p role="status" className="muted" style={{marginTop:8}}>称呼已保存。</p>}{error&&<p className="settings-error" role="alert">{error}</p>}
 </section>;
}
