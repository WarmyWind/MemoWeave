import {test} from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import {zstdDecompressSync} from 'node:zlib';
import {probe,validateProbe} from '../probe.mjs';
const local=port=>({schema_version:1,provider:'openai_compatible',endpoint:`http://127.0.0.1:${port}/v1`,model:'explicit-protocol-fixture',route:'loopback',api_key:null});
async function server(handler,fn){const s=http.createServer(handler);await new Promise(r=>s.listen(0,'127.0.0.1',r));try{await fn(s.address().port)}finally{s.closeAllConnections();await new Promise(r=>s.close(r))}}
test('closed configuration refuses work text, tools, URL credentials, Codex OAuth and remote HTTP',async()=>{
 for(const c of [{...local(1),text:'private work'}, {...local(1),tools:[]},{...local(1),endpoint:'http://secret@127.0.0.1/v1'},{...local(1),endpoint:'http://example.invalid/v1'},{...local(1),endpoint:'http://2130706433/v1'},{schema_version:1,provider:'openai_codex',route:'external_https',endpoint:'https://chatgpt.com/backend-api',model:'gpt-6.1-sol',api_key:'explicit'}]){assert.throws(()=>validateProbe(c));assert.equal((await probe(c)).requests,0)}
 const r=await probe({...local(1),route:'external_https',endpoint:'https://example.invalid/v1'});assert.equal(r.code,'credential_required');assert.equal(r.requests,0);
});
test('actual Pi API adapter sends only its fixed public ping and returns no response body or secret',async()=>{
 let count=0;await server(async(req,res)=>{count++;let raw='';for await(const chunk of req)raw+=chunk;const b=JSON.parse(raw);assert.equal(req.url,'/v1/chat/completions');assert.equal(b.messages.length,1);assert.equal(b.messages[0].content,'Reply OK.');assert.equal(b.tools,undefined);assert.equal(b.max_completion_tokens??b.max_tokens,512);assert.equal(req.headers.authorization,'Bearer explicit-probe-canary-not-real');res.writeHead(200,{'Content-Type':'text/event-stream'});res.end('data: '+JSON.stringify({id:'explicit-fixture',object:'chat.completion.chunk',created:0,model:b.model,choices:[{index:0,delta:{role:'assistant',content:'OK'},finish_reason:null}]})+'\n\ndata: '+JSON.stringify({id:'explicit-fixture',choices:[{index:0,delta:{},finish_reason:'stop'}]})+'\n\ndata: [DONE]\n\n');},async port=>{const r=await probe({...local(port),api_key:'explicit-probe-canary-not-real'});assert.equal(r.state,'connected',JSON.stringify(r));assert.equal(r.pi_version,'1.10.0');assert.equal(r.requests,1);assert.equal(r.provider,'openai_compatible');assert.equal(r.modelId,'explicit-protocol-fixture');assert.equal(r.resolvedApi,'openai-completions');assert.equal(r.supportsImage,false);assert.equal(typeof r.latencyMs,'number');assert.equal(r.replyPreview,'OK');assert(!JSON.stringify(r).includes('canary'));});assert.equal(count,1);
});
test('unauthorized responses do not retry or echo hostile server error text',async()=>{let n=0;await server((req,res)=>{n++;res.writeHead(401,{'Content-Type':'application/json'});res.end(JSON.stringify({error:{message:'explicit-secret-echo-canary',type:'invalid_api_key'}}));},async port=>{const r=await probe({...local(port),api_key:'explicit-secret-echo-canary'});assert.equal(r.code,'unauthorized');assert.equal(r.requests,1);assert(!JSON.stringify(r).includes('canary'))});assert.equal(n,1)});
test('custom OpenAI-compatible API path such as /v2/chat/completions is bound cleanly', async ()=>{
 let seenUrl='';
 await server(async(req,res)=>{seenUrl=req.url;res.writeHead(200,{'Content-Type':'text/event-stream'});res.end('data: '+JSON.stringify({id:'v2-fix',object:'chat.completion.chunk',created:0,model:'qianfan-code-latest',choices:[{index:0,delta:{role:'assistant',content:'OK'},finish_reason:null}]})+'\n\ndata: '+JSON.stringify({id:'v2-fix',choices:[{index:0,delta:{},finish_reason:'stop'}]})+'\n\ndata: [DONE]\n\n');},async port=>{
  const r=await probe({...local(port),endpoint:`http://127.0.0.1:${port}/v2`,model:'qianfan-code-latest',api_key:'explicit-api-canary'});
  assert.equal(r.state,'connected',JSON.stringify(r));
  assert.equal(r.requests,1);
  assert.equal(seenUrl,'/v2/chat/completions');
 });
});
test('redirect is not followed and network failure uses a closed code',async()=>{let n=0;await server((req,res)=>{n++;res.writeHead(302,{Location:'http://127.0.0.1:1/other'});res.end();},async port=>{const r=await probe(local(port));assert.equal(r.code,'connection_failed');assert.equal(r.requests,1)});assert.equal(n,1);const r=await probe(local(1));assert.equal(r.state,'failed');assert(!JSON.stringify(r).includes('ECONNREFUSED'))});
test('actual Pi Anthropic adapter binds its root or v1 URL and API-key header to one request',async()=>{
 let count=0;await server(async(req,res)=>{count++;let raw='';for await(const b of req)raw+=b;const body=JSON.parse(raw);assert.equal(req.url,'/v1/messages?beta=true');assert.equal(req.headers['x-api-key'],'explicit-anthropic-canary');assert.equal(body.messages.length,1);assert.equal(body.tools,undefined);res.writeHead(401,{'Content-Type':'application/json'});res.end(JSON.stringify({type:'error',error:{type:'authentication_error',message:'explicit-anthropic-canary'}}));},async port=>{
  for(const suffix of ['','/v1']){const r=await probe({...local(port),provider:'anthropic_messages',endpoint:`http://127.0.0.1:${port}${suffix}`,api_key:'explicit-anthropic-canary'});assert.equal(r.code,'unauthorized');assert.equal(r.requests,1);assert(!JSON.stringify(r).includes('canary'));}
 });assert.equal(count,2);
});
