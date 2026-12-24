import {test} from 'node:test';
import assert from 'node:assert/strict';
import {configuredModel,configuredStream,validateConfiguration} from '../model-routing.mjs';
import {validateFrame} from '../protocol.mjs';
import {randomUUID} from 'node:crypto';
const api=()=>({provider:'openai_compatible',route:'external_https',endpoint:'https://api.example.invalid/v1',model:'fixture-model',api_key:'explicit-test-api-key'});
test('custom OpenAI-compatible API base paths bind exact completions URLs and reject Codex OAuth',()=>{
 assert.throws(()=>validateConfiguration({provider:'openai_codex',route:'external_https',endpoint:'https://chatgpt.com/backend-api',model:'gpt-6.1-sol',api_key:'explicit-not-a-real-oauth-token'}));
 for(const suffix of ['/v1','/v2','/compatible-mode/v1','/v2/tokenplan/personal']){
  const c=validateConfiguration({...api(),endpoint:'https://api.example.invalid'+suffix});
  const m=configuredModel(c);
  assert.equal(m.api,'openai-completions');
  assert.equal(m.baseUrl,'https://api.example.invalid'+suffix);
 }
 for(const bad of ['https://api.example.invalid/','https://api.example.invalid/v1/../v2','https://api.example.invalid/v1?token=canary','http://127.0.0.1:19315/','https://127.0.0.1:8080/v1']){
  assert.throws(()=>validateConfiguration({...api(),endpoint:bad}));
 }
});
test('explicit remote provider envelopes remain closed and API providers keep their adapters',()=>{
 const c=api();assert.equal(validateFrame({schema_version:1,type:'initialize',request_id:randomUUID(),session:randomUUID(),tools:[],...c}).model,'fixture-model');
 assert.throws(()=>validateFrame({schema_version:1,type:'initialize',request_id:randomUUID(),session:randomUUID(),tools:[],...c,auth_file:'C:/arbitrary-file'}));
 assert.equal(configuredModel({...c,provider:'openai_compatible',endpoint:'https://example.invalid/v2'}).api,'openai-completions');
 assert.equal(configuredModel({...c,provider:'anthropic_messages',endpoint:'https://example.invalid/v1'}).api,'anthropic-messages');
});
test('API requests can retry a transient socket reset with a fresh permit',async()=>{
 const configuration={...api(),endpoint:'https://qianfan.example.invalid/v2/tokenplan/personal'};
 const permits=[],attempts=[];
 const stream=configuredStream(configuration,{
  beforeRequest:async witness=>{permits.push(witness)},
  fetch:async(input,init)=>{
   const url=typeof input==='string'?input:input.url;
   attempts.push({url,body:Buffer.from(init.body)});
   if(attempts.length===1)throw new TypeError('fixture connection reset',{cause:{code:'ECONNRESET'}});
   return new Response(JSON.stringify({error:{message:'fixture terminates after retry'}}),{status:400});
  },
 });
 await stream(configuredModel(configuration),{messages:[{role:'user',content:'Reply OK.',timestamp:0}]}).result();
 assert.equal(permits.length,2);
 assert.deepEqual(permits[0],permits[1]);
 assert.equal(attempts.length,2);
 assert.equal(attempts[0].url,'https://qianfan.example.invalid/v2/tokenplan/personal/chat/completions');
 assert.deepEqual(attempts[0],attempts[1]);
});
