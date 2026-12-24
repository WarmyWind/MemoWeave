import {test} from 'node:test';
import assert from 'node:assert/strict';
import {failureDetails} from '../failure-diagnostics.mjs';

test('failure diagnostics expose only closed metadata, never provider messages or credentials',()=>{
 const privateText='Bearer never-export-this-token; https://private.invalid/?secret=never-export-this-token; private work quotation';
 assert.deepEqual(failureDetails({errorMessage:privateText},401),{code:'http_error',http_status:401});
 assert.deepEqual(failureDetails({message:privateText}),{code:'unknown',http_status:null});
 for(const status of [null,undefined,'401',0,99,600,999])assert.equal(failureDetails(privateText,status).http_status,null);
 assert(!JSON.stringify(failureDetails(privateText,429)).includes('never-export'));
});
test('native admission and actual SDK error forms are distinguished without free-text details',()=>{
 for(const [error,code] of [
  ['model_admission_timeout','model_admission_timeout'],['model_request_denied','model_admission_denied'],
  ['No tool output found for function call','missing_tool_output'],['Duplicate item id','duplicate_item'],
  ['Codex stream ended without a stop reason','incomplete_stream'],['fetch failed ECONNRESET','network'],
  ['maximum context length exceeded','context_limit'],['Failed to parse tool arguments','invalid_tool_arguments'],
 ])assert.equal(failureDetails(new Error(error),200).code,code);
});
