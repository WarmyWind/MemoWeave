import {test} from 'node:test';
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {createDecoder,MAX_FRAME,validateFrame,runLimits} from '../protocol.mjs';
const frame=()=>({schema_version:1,type:'initialize',request_id:randomUUID(),session:randomUUID(),endpoint:'http://127.0.0.1:19301/v1',model:'local-qwen',tools:[]});

test('native run budgets are closed presets and cannot carry approval, arbitrary limits or install fields',()=>{
 const prompt={schema_version:1,type:'prompt',request_id:randomUUID(),session:randomUUID(),text:'Run budget contract only'};
 assert.equal(runLimits().duration_ms,120000);assert.equal(runLimits('question').model_requests,12);assert.equal(runLimits('work').duration_ms,600000);assert.equal(runLimits('work').tool_calls,64);
 for(const budget of ['standard','question','work'])assert.equal(validateFrame({...prompt,budget}).budget,budget);
 for(const budget of [null,[],['work'],{},true,600000,'unlimited','__proto__'])assert.throws(()=>validateFrame({...prompt,budget}));
 for(const extra of [{duration_ms:99999999},{approved:true},{permissions:'full_access'},{install_command:'npm install -g unsafe'}])assert.throws(()=>validateFrame({...prompt,budget:'work',...extra}));
 assert.throws(()=>validateFrame({...frame(),budget:'work'}));
});
test('closed local model configuration does not inherit external endpoints or credentials',()=>{
 assert.equal(validateFrame(frame()).type,'initialize');
 for(const endpoint of ['https://example.com/v1','http://localhost.example.com/v1','http://user:secret@127.0.0.1/v1','file:///v1','http://127.0.0.1/v1?key=secret'])assert.throws(()=>validateFrame({...frame(),endpoint}));
 assert.equal(validateFrame({...frame(),api_key:'explicit-core-pipe-test-key'}).type,'initialize');
 for(const api_key of ['',null,123,'invalid\r\nheader','x'.repeat(4097)])assert.throws(()=>validateFrame({...frame(),api_key}));
 assert.throws(()=>validateFrame({...frame(),api_key:'explicit-core-pipe-test-key',endpoint:'https://example.com/v1'}));
});
test('fragmented UTF8 work messages and multiple JSONL envelopes retain exact text',()=>{
 const values=[],errors=[],decode=createDecoder(v=>values.push(v),e=>errors.push(e));
 const data=Buffer.from(JSON.stringify({schema_version:1,type:'prompt',request_id:randomUUID(),session:randomUUID(),text:'核对三点的交办，不能当成二点。'})+'\n');
 for(const b of data)decode(Buffer.from([b]));decode(data);assert.equal(values.length,2);assert.equal(values[0].text,values[1].text);assert.deepEqual(errors,[]);
});
test('oversized nonterminated input and unknown commands are rejected without echoing content',()=>{
 const errors=[],decode=createDecoder(()=>assert.fail(),e=>errors.push(e));decode(Buffer.alloc(MAX_FRAME+1,65));assert.deepEqual(errors,['message_too_large']);
 assert.throws(()=>validateFrame({...frame(),type:'shell_execute',command:'arbitrary'}));
});
test('tool capability declarations cannot smuggle execute code or duplicate names',()=>{
 const tool={name:'read_memory',description:'Read exact scoped evidence',parameters:{type:'object',properties:{query:{type:'string'}},required:['query'],additionalProperties:false}};
 assert.equal(validateFrame({...frame(),tools:[tool]}).tools.length,1);
 assert.throws(()=>validateFrame({...frame(),tools:[tool,tool]}));
 assert.throws(()=>validateFrame({...frame(),tools:[{...tool,execute:'shell()'}]}));
});
