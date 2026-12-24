import {useEffect,useRef,useState} from 'react';
import {request,type OnboardingProgress,type OnboardingStepState} from '../../bridge';

const fresh=():OnboardingProgress=>({revision:1,step:null,steps:['pending','pending','pending','pending'],dismissed:false});
export function useOnboarding(connected:boolean){
 const [progress,setProgress]=useState<OnboardingProgress|null>(null),[open,setOpen]=useState(false),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const current=useRef(progress),alive=useRef(true),working=useRef(false),localOnly=useRef(false),navigated=useRef(false);current.current=progress;
 useEffect(()=>{alive.current=true;return()=>{alive.current=false}},[]);
 useEffect(()=>{if(!connected)return;let live=true;void request({kind:'get_onboarding_progress'}).then(v=>{if(live&&v.kind==='onboarding_progress'){current.current=v.progress;setProgress(v.progress);setOpen(!v.progress.dismissed&&!navigated.current);localOnly.current=false}}).catch(()=>{if(live){const next=fresh();current.current=next;setProgress(next);localOnly.current=true;setError('引导进度暂时无法保存，本次仍可浏览或跳过。')}});return()=>{live=false}},[connected]);
 async function save(next:OnboardingProgress){
  if(working.current)return;working.current=true;setBusy(true);
  try{
   let saved=next;
   if(!localOnly.current){const v=await request({kind:'save_onboarding_progress',expected_revision:current.current?.revision??1,step:next.step,steps:next.steps,dismissed:next.dismissed});if(v.kind!=='onboarding_progress')throw Error('引导进度回执无法核对。');saved=v.progress}
   if(alive.current){current.current=saved;setProgress(saved);setOpen(!saved.dismissed&&!navigated.current)}
  }catch(e){
   if(!alive.current)return;
   if((e as{code?:string}).code==='onboarding_changed'){
    const v=await request({kind:'get_onboarding_progress'}).catch(()=>null);if(v?.kind==='onboarding_progress'){current.current=v.progress;setProgress(v.progress);setOpen(!v.progress.dismissed&&!navigated.current)}setError('进度已在其他操作中更新，请按当前步骤继续。');
   }else{localOnly.current=true;current.current=next;setProgress(next);setOpen(!next.dismissed&&!navigated.current);setError('本次进度暂未保存，仍可继续浏览或跳过；重启后可能需重新查看。')}
  }finally{working.current=false;if(alive.current)setBusy(false)}
 }
 function navigate(){navigated.current=true;setOpen(false)}
 function start(){navigated.current=false;const next=current.current||fresh();const done=next.steps.every(s=>s!=='pending');const startStep=done||next.dismissed&&next.step===3?0:(next.step??0);return save({...next,step:startStep,dismissed:false})}
 function visit(step:OnboardingProgress['step']){const next=current.current||fresh();return save({...next,step,dismissed:false})}
 function advance(state:OnboardingStepState){const next=current.current;if(!next)return Promise.resolve();if(next.step===null)return start();const steps=[...next.steps] as OnboardingProgress['steps'];steps[next.step]=state;return save({...next,steps,step:Math.min(3,next.step+1) as 0|1|2|3,dismissed:next.step===3})}
 function skipAll(){const next=current.current||fresh();return save({...next,step:next.step??0,steps:next.steps.map(v=>v==='pending'?'skipped':v) as OnboardingProgress['steps'],dismissed:true})}
 return{progress,open,busy,error,start,visit,advance,skipAll,navigate};
}
