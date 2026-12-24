// Actual Pi SDK/HTTP requests, controlled service responses; no model quality claim.
import {test} from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import {spawn} from 'node:child_process';
import {randomUUID,createHash} from 'node:crypto';
import {fileURLToPath} from 'node:url';
import {requestWitness} from '../model-routing.mjs';
const host=fileURLToPath(new URL('../host.mjs',import.meta.url));
const pause=ms=>new Promise(r=>setTimeout(r,ms));
async function until(fn){const at=Date.now();while(!fn()){assert(Date.now()-at<10000,'bounded model admission wait');await pause(10)}}
function open(legacyToolClock=false){
 const args=legacyToolClock?['--import',new URL('./fixtures/legacy-tool-clock.mjs',import.meta.url).href,host]:[host];
 const child=spawn(process.execPath,args,{windowsHide:true,stdio:['pipe','pipe','pipe'],env:{SystemRoot:process.env.SystemRoot}}),events=[],errors=[];let buffer='';
 child.stdout.on('data',b=>{buffer+=b;for(;;){const i=buffer.indexOf('\n');if(i<0)break;events.push(JSON.parse(buffer.slice(0,i)));buffer=buffer.slice(i+1)}});child.stderr.on('data',b=>errors.push(String(b)));const session=randomUUID();
 return{child,events,errors,send(type,fields={}){const id=fields.request_id||randomUUID();child.stdin.write(JSON.stringify({schema_version:1,type,session,request_id:id,...fields})+'\n');return id;},permit(e,allowed,fields={}){this.send('model_permit',{request_id:e.run,call_id:e.call_id,context_sha256:e.context_sha256,allowed,...fields})}};
}
async function server(handler,fn){const s=http.createServer(handler);await new Promise(r=>s.listen(0,'127.0.0.1',r));try{await fn(s.address().port)}finally{s.closeAllConnections();await new Promise(r=>s.close(r))}}
function reply(res,delta,finish){res.writeHead(200,{'content-type':'text/event-stream'});res.end('data: '+JSON.stringify({id:'controlled',object:'chat.completion.chunk',created:0,model:'protocol-fixture',choices:[{index:0,delta,finish_reason:null}]})+'\n\ndata: '+JSON.stringify({id:'controlled',choices:[{index:0,delta:{},finish_reason:finish}]})+'\n\ndata: [DONE]\n\n')}
test('actual SDK HTTP failure preserves status but does not export the service error body',async()=>{
 let count=0;await server((req,res)=>{count++;res.writeHead(401,{'content-type':'application/json'});res.end(JSON.stringify({error:{message:'explicit private service fixture never-export-provider-body',type:'authentication_error'}}))},async port=>{
  const h=open();try{await initialize(h,port);h.send('prompt',{text:'Transport classification fixture only.'});await until(()=>h.events.some(e=>e.type==='model_request'));h.permit(h.events.find(e=>e.type==='model_request'),true);await until(()=>h.events.some(e=>e.type==='finished'));const done=h.events.find(e=>e.type==='finished');assert.equal(done.state,'failed');assert.deepEqual(done.failure_detail,{code:'http_error',http_status:401});assert.equal(count,1);assert(!JSON.stringify(h.events).includes('never-export-provider-body'));}finally{h.child.kill()}
 });
});
test('a native check beyond five seconds stays gated until its exact permit, then the same worker accepts a next turn',async()=>{
 let count=0;await server(async(req,res)=>{count++;for await(const _ of req){};reply(res,{role:'assistant',content:'Explicit transport fixture.'},'stop')},async port=>{
  const h=open();try{
   await initialize(h,port);h.send('prompt',{text:'First controlled admission delay.',budget:'question'});
   await until(()=>h.events.some(e=>e.type==='model_request'));const first=h.events.find(e=>e.type==='model_request');
   await pause(5500);assert.equal(count,0);assert(!h.events.some(e=>e.type==='finished'));
   h.permit(first,true);await until(()=>h.events.filter(e=>e.type==='finished').length===1);
   assert.equal(h.events.find(e=>e.type==='finished').state,'completed');assert.equal(count,1);
   h.send('prompt',{text:'Second controlled turn on the same SDK worker.',budget:'question'});
   await until(()=>h.events.filter(e=>e.type==='model_request').length===2);
   const second=h.events.filter(e=>e.type==='model_request')[1];assert.notEqual(second.call_id,first.call_id);
   h.permit(second,true);await until(()=>h.events.filter(e=>e.type==='finished').length===2);
   assert(h.events.filter(e=>e.type==='finished').every(e=>e.state==='completed'));assert.equal(count,2);assert.deepEqual(h.errors,[]);
  }finally{h.child.kill()}
 });
});
test('actual SDK small streaming deltas are coalesced exactly before the native terminal frame',async()=>{
 const piece='明确的协议文字片段。',expected=piece.repeat(200);let count=0;
 await server(async(req,res)=>{count++;for await(const _ of req){};res.writeHead(200,{'content-type':'text/event-stream'});
  const rows=Array.from({length:200},()=>({id:'controlled-stream',choices:[{index:0,delta:{content:piece},finish_reason:null}]}));
  rows.push({id:'controlled-stream',choices:[{index:0,delta:{},finish_reason:'stop'}]});
  res.end(rows.map(r=>'data: '+JSON.stringify(r)+'\n\n').join('')+'data: [DONE]\n\n');
 },async port=>{const h=open();try{await initialize(h,port);h.send('prompt',{text:'Explicit streaming protocol fixture; not a real model answer.'});await until(()=>h.events.some(e=>e.type==='model_request'));h.permit(h.events.find(e=>e.type==='model_request'),true);await until(()=>h.events.some(e=>e.type==='finished'));
  const deltas=h.events.filter(e=>e.type==='text_delta');assert.equal(deltas.map(e=>e.text).join(''),expected);assert(deltas.length<25,'Do not force native full-context checks for each tiny provider delta');assert.equal(h.events.find(e=>e.type==='finished').state,'completed');assert.equal(count,1);assert.deepEqual(h.errors,[]);
 }finally{h.child.kill()}});
});
async function initialize(h,port,tools=[]){await until(()=>h.events.some(e=>e.type==='ready'));h.send('initialize',{endpoint:`http://127.0.0.1:${port}/v1`,model:'protocol-fixture',tools});await until(()=>h.events.some(e=>e.type==='initialized'));}
test('a connection reset can retry the same body only with a fresh native permit', async () => {
 for (const permitRetry of [true, false]) {
  const bodies = [];
  await server(async (req, res) => {
   let body = '';
   for await (const chunk of req) body += chunk;
   bodies.push(body);
   if (bodies.length === 1) {
    req.socket.destroy();
   } else {
    reply(res, {role:'assistant',content:'Controlled transport recovery fixture.'}, 'stop');
   }
  }, async port => {
   const host = open();
   try {
    await initialize(host, port);
    host.send('prompt', {text:'Controlled connection reset fixture.'});
    const permits = () => host.events.filter(event => event.type === 'model_request');
    const terminal = () => host.events.find(event => event.type === 'finished');
    await until(() => permits().length === 1);
    host.permit(permits()[0], true);
    await until(() => permits().length === 2 || terminal());
    assert.equal(permits().length, 2, 'the retry must request a fresh native permit');
    const [first, second] = permits();
    assert.notEqual(first.call_id, second.call_id);
    assert.equal(first.context_sha256, second.context_sha256);
    assert.equal(first.input_bytes, second.input_bytes);
    assert.equal(bodies.length, 1, 'no retry body before the new permit');
    host.permit(second, permitRetry);
    await until(terminal);
    assert.equal(terminal().state, permitRetry ? 'completed' : 'failed');
    assert.equal(bodies.length, permitRetry ? 2 : 1);
    if (permitRetry) assert.equal(bodies[0], bodies[1]);
    assert.deepEqual(host.errors, []);
   } finally {
    host.child.kill();
   }
  });
 }
});
test('wire body witness is bounded, exact, and does not include authorization headers',async()=>{
 const body='{"explicit":"fixture"}',a=await requestWitness('http://127.0.0.1',{body,headers:{authorization:'Bearer never-in-witness'}});assert.equal(a.input_bytes,Buffer.byteLength(body));assert.equal(a.context_sha256,createHash('sha256').update(body).digest('hex'));assert(!JSON.stringify(a).includes('Bearer'));
 assert.deepEqual(await requestWitness(new Request('http://127.0.0.1',{method:'POST',body})),a);await assert.rejects(()=>requestWitness('',{body:Buffer.alloc(1048577)}));await assert.rejects(()=>requestWitness('',{body:null}));
});
test('absent denied and forged admission never send a body; a matching permit sends once',async()=>{
 let count=0,body;await server(async(req,res)=>{count++;let raw='';for await(const b of req)raw+=b;body=raw;reply(res,{role:'assistant',content:'Controlled protocol response.'},'stop')},async port=>{
  const h=open();try{await initialize(h,port);h.send('prompt',{text:'Explicit request admission canary.'});await until(()=>h.events.some(e=>e.type==='model_request'));const e=h.events.find(e=>e.type==='model_request');await pause(100);assert.equal(count,0);assert(!JSON.stringify(e).includes('canary'));assert(e.input_bytes>0);
   h.permit(e,true,{context_sha256:'0'.repeat(64)});await until(()=>h.events.some(v=>v.type==='error'));assert.equal(count,0);h.permit(e,true);await until(()=>h.events.some(v=>v.type==='finished'));assert.equal(count,1);assert.equal(e.input_bytes,Buffer.byteLength(body));assert.equal(e.context_sha256,createHash('sha256').update(body).digest('hex'));h.permit(e,true);await pause(50);assert.equal(count,1);assert.deepEqual(h.errors,[]);
  }finally{h.child.kill()}
  const denied=open();try{await initialize(denied,port);denied.send('prompt',{text:'Explicit denied request.'});await until(()=>denied.events.some(e=>e.type==='model_request'));denied.permit(denied.events.find(e=>e.type==='model_request'),false);await until(()=>denied.events.some(e=>e.type==='finished'));assert.equal(count,1);assert.equal(denied.events.find(e=>e.type==='finished').state,'failed');}finally{denied.child.kill()}
 });
});
test('tool result continuation requires another permit and denied continuation sends zero additional bodies',async()=>{
 let count=0;await server(async(req,res)=>{count++;for await(const _ of req){};reply(res,{role:'assistant',tool_calls:[{index:0,id:'controlled-call',type:'function',function:{name:'memory_search',arguments:'{"query":"controlled"}'}}]},'tool_calls')},async port=>{
  const h=open();try{await initialize(h,port,[{name:'memory_search',description:'Controlled query',parameters:{type:'object',properties:{query:{type:'string'}},required:['query'],additionalProperties:false}}]);h.send('prompt',{text:'Call memory_search exactly once.'});await until(()=>h.events.some(e=>e.type==='model_request'));const first=h.events.find(e=>e.type==='model_request');h.permit(first,true);await until(()=>h.events.some(e=>e.type==='tool_request'));const tool=h.events.find(e=>e.type==='tool_request');h.send('tool_result',{request_id:tool.run,call_id:tool.call_id,text:'Explicit source fixture. This is not real user work.',is_error:false});await until(()=>h.events.filter(e=>e.type==='model_request').length===2);const second=h.events.filter(e=>e.type==='model_request')[1];assert.notEqual(first.context_sha256,second.context_sha256);assert.notEqual(first.call_id,second.call_id);assert.equal(count,1);h.permit(second,false);await until(()=>h.events.some(e=>e.type==='finished'));assert.equal(count,1);assert(!h.events.some(e=>e.type==='text_delta'));assert.deepEqual(h.errors,[]);
  }finally{h.child.kill()}
 });
});
test('cancel while awaiting model admission leaves no HTTP request and actually exits on shutdown',async()=>{
 let count=0;await server((req,res)=>{count++;reply(res,{role:'assistant',content:'Unexpected'},'stop')},async port=>{
  const h=open();try{await initialize(h,port);h.send('prompt',{text:'Explicit cancellation fixture.'});await until(()=>h.events.some(e=>e.type==='model_request'));h.send('cancel');await until(()=>h.events.some(e=>e.type==='cancelled'));assert.equal(count,0);h.send('shutdown');await until(()=>h.child.exitCode!==null);assert.equal(h.child.exitCode,0);assert.equal(count,0);assert.deepEqual(h.errors,[]);}finally{h.child.kill()}
 });
});

test('a still-owned Core tool waits for its real result under the existing run deadline',async()=>{
 let requests=0;
 await server((req,res)=>{requests++;reply(res,requests===1?{role:'assistant',tool_calls:[{index:0,id:'owned-copy-control',type:'function',function:{name:'write_markdown',arguments:'{"name":"control.md","text":"Explicit protocol fixture, no actual user file."}'}}]}:{role:'assistant',content:'Actual Core result acknowledged.'},requests===1?'tool_calls':'stop')},async port=>{
  const h=open(true);try{
   await initialize(h,port,[{name:'write_markdown',description:'Explicit protocol control only',parameters:{type:'object',properties:{name:{type:'string'},text:{type:'string'}},required:['name','text'],additionalProperties:false}}]);
   h.send('prompt',{text:'Explicit owned Core operation control.',budget:'work'});
   await until(()=>h.events.some(e=>e.type==='model_request'));h.permit(h.events.find(e=>e.type==='model_request'),true);
   await until(()=>h.events.some(e=>e.type==='tool_request'));const tool=h.events.find(e=>e.type==='tool_request');
   await pause(80);assert(!h.events.some(e=>e.type==='finished'||e.type==='error'),'the legacy independent timer must not discard a live Core operation');
   h.send('tool_result',{request_id:tool.run,call_id:tool.call_id,text:'Core-controlled software test result, no user file.',is_error:false});
   await until(()=>h.events.filter(e=>e.type==='model_request').length===2);h.permit(h.events.filter(e=>e.type==='model_request')[1],true);
   await until(()=>h.events.some(e=>e.type==='finished'));assert.equal(h.events.find(e=>e.type==='finished').state,'completed');assert.deepEqual(h.errors,[]);
  }finally{h.child.kill()}
 });
});

test('a bounded work loop ends as budget exhaustion rather than false completion',async()=>{
 let requests=0;await server(async(req,res)=>{requests++;for await(const _ of req){};reply(res,{role:'assistant',tool_calls:[{index:0,id:'bounded-call-'+requests,type:'function',function:{name:'memory_search',arguments:'{"query":"explicit protocol-loop fixture"}'}}]},'tool_calls')},async port=>{
  const h=open();try{
   await initialize(h,port,[{name:'memory_search',description:'Controlled loop protocol fixture, not real memory or model quality',parameters:{type:'object',properties:{query:{type:'string'}},required:['query'],additionalProperties:false}}]);
   h.send('prompt',{text:'Explicit bounded protocol-loop fixture.',budget:'work'});
   const admitted=new Set(),answered=new Set();
   const at=Date.now();while(!h.events.some(e=>e.type==='finished')){
    assert(Date.now()-at<20000,'bounded real worker protocol loop');
    for(const event of h.events){if(event.type==='model_request'&&!admitted.has(event.call_id)){admitted.add(event.call_id);h.permit(event,true)}if(event.type==='tool_request'&&!answered.has(event.call_id)){answered.add(event.call_id);h.send('tool_result',{request_id:event.run,call_id:event.call_id,text:'Explicit controlled protocol result; not user work.',is_error:false})}}
    await pause(5);
   }
   const done=h.events.find(e=>e.type==='finished');assert.equal(done.state,'failed');assert.equal(done.error_code,'run_budget_exhausted');assert.equal(requests,16);assert(admitted.size<=16);assert(answered.size<=16);assert.deepEqual(h.errors,[]);
  }finally{h.child.kill()}
 });
});
