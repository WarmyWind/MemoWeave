// Bounded adjacent text only; tools and terminal events explicitly flush it.
// Native validation still runs for every resulting frame.
export function createTextBuffer(send){
 let text='',bytes=0,timer=null,closed=false;
 const flush=()=>{
  if(timer!==null){clearTimeout(timer);timer=null}
  if(!text||closed)return;
  const value=text;text='';bytes=0;send(value);
 };
 return {
  write(value){
   if(closed||!value)return;text+=value;bytes+=Buffer.byteLength(value);
   if(bytes>=512)flush();else if(timer===null)timer=setTimeout(flush,100);
  },
  flush,
  clear(){if(timer!==null)clearTimeout(timer);timer=null;text='';bytes=0;closed=true},
 };
}
