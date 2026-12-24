// Closed metadata only. Provider messages, URLs, headers and payloads stay out.
export function failureDetails(error,httpStatus=null){
 const text=(typeof error==='string'?error:typeof error?.errorMessage==='string'?error.errorMessage:typeof error?.message==='string'?error.message:'').slice(0,4096);
 const patterns=[
  ['model_admission_timeout',/\bmodel_admission_timeout\b/],
  ['model_admission_denied',/\bmodel_request_denied\b/],
  ['tool_timeout',/\btool_timeout\b/],
  ['missing_tool_output',/no tool output|no tool call found|tool.*output.*missing|missing.*tool.*output/i],
  ['duplicate_item',/duplicate.*(?:item|id)|(?:item|id).*already exists/i],
  ['invalid_tool_arguments',/invalid.*tool.*arg|failed to parse.*(?:tool|arg)|invalid.*json.*(?:tool|arg)/i],
  ['context_limit',/context (?:window|length)|maximum context|too many tokens/i],
  ['incomplete_stream',/stream (?:ended|closed)|without a stop reason|premature close|terminated/i],
  ['network',/fetch failed|ECONNRESET|ECONNREFUSED|ETIMEDOUT|ENOTFOUND|EAI_AGAIN/i],
 ];
 const code=patterns.find(([,pattern])=>pattern.test(text))?.[0]||
  (Number.isInteger(httpStatus)&&httpStatus>=400?'http_error':'unknown');
 return {code,http_status:Number.isInteger(httpStatus)&&httpStatus>=100&&httpStatus<=599?httpStatus:null};
}
