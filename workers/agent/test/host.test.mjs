import {test} from 'node:test';
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {fileURLToPath} from 'node:url';
const host=fileURLToPath(new URL('../host.mjs',import.meta.url));
function open(){
 const child=spawn(process.execPath,[host],{windowsHide:true,stdio:['pipe','pipe','pipe'],env:{PATH:process.env.PATH,SystemRoot:process.env.SystemRoot,TEMP:process.env.TEMP}}),events=[],errors=[];let buffer='';
 child.stdout.on('data',b=>{buffer+=b.toString();for(;;){const end=buffer.indexOf('\n');if(end<0)break;events.push(JSON.parse(buffer.slice(0,end)));buffer=buffer.slice(end+1)}});child.stderr.on('data',b=>errors.push(b.toString()));
 const session=randomUUID();return{child,events,errors,send(type,fields={}){const id=randomUUID();child.stdin.write(JSON.stringify({schema_version:1,type,session,request_id:id,...fields})+'\n');return id}};
}
async function wait(fn,ms=5000){const end=Date.now()+ms;while(!fn()){assert(Date.now()<end,'host test timeout');await new Promise(r=>setTimeout(r,10));}}
test('invalid initialization is rejected without a model request or credential echo',async()=>{
 const h=open();try{await wait(()=>h.events.some(e=>e.type==='ready'));h.send('initialize',{endpoint:'https://example.com/v1?secret=credential-canary',model:'local',tools:[]});await wait(()=>h.events.some(e=>e.type==='error'));assert(!JSON.stringify(h.events).includes('credential-canary'));assert(!h.events.some(e=>e.type==='initialized'));assert.deepEqual(h.errors,[]);}finally{h.child.kill()}
});
test('model connection failure is explicit and shutdown waits for the Pi loop before actual exit',async()=>{
 const h=open();try{await wait(()=>h.events.some(e=>e.type==='ready'));h.send('initialize',{endpoint:'http://127.0.0.1:19998/v1',model:'no-server-test',tools:[]});await wait(()=>h.events.some(e=>e.type==='initialized'));const run=h.send('prompt',{text:'连接失败测试，不能编造回答。'});await wait(()=>h.events.some(e=>e.type==='model_request'));const request=h.events.find(e=>e.type==='model_request');h.send('model_permit',{request_id:run,call_id:request.call_id,context_sha256:request.context_sha256,allowed:true});await wait(()=>h.events.some(e=>e.type==='finished'),15000);const final=h.events.find(e=>e.type==='finished');assert.equal(final.state,'failed');assert.equal(final.error_code,'model_request_failed');assert(!h.events.some(e=>e.type==='text_delta'));h.send('shutdown');await wait(()=>h.child.exitCode!==null);assert.equal(h.child.exitCode,0);assert(h.events.some(e=>e.type==='stopped'));assert.deepEqual(h.errors,[]);}finally{h.child.kill()}
});
test('oversized nonterminated input terminates the worker instead of allocating indefinitely',async()=>{
 const h=open();try{await wait(()=>h.events.some(e=>e.type==='ready'));h.child.stdin.write(Buffer.alloc(262145,65));await wait(()=>h.child.exitCode!==null);assert.equal(h.child.exitCode,1);assert(h.events.some(e=>e.error_code==='message_too_large'));}finally{h.child.kill()}
});
