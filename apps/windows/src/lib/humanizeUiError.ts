/**
 * Centralized UI error humanization layer (Phase 6 — Calm, Anxiety-Free Chinese UX).
 *
 * Invariants:
 * 1. Preserves already-clear Chinese error copy verbatim (zero specificity loss).
 * 2. Translates raw `snake_case` codes, HTTP 401/403/429/5xx dumps, network/proxy errors,
 *    SQLite/serde/JSON/OS exceptions, and English stack traces into calm Chinese that states:
 *      (a) what happened, (b) data/progress safety, (c) clear next action.
 * 3. Zero engineering jargon (`落盘`, `削波`, `VAD`, `ASR`, raw JSON, bare `snake_case`).
 */

const CJK_RE = /[\u4e00-\u9fff]/;
const BARE_SNAKE_CODE_RE = /^[a-z][a-z0-9]*(?:_[a-z0-9]+)+$/i;

export const KNOWN_UI_ERROR_CODE_MAP: Readonly<Record<string, string>> = {
  llm_error_auto_paused:
    '模型调用遇到异常，任务已在当前断点安全暂停（已完成结果已保留）。请检查模型登录状态、记忆授权或网络连接后点击「重试继续」。',
  token_budget_reached:
    '已达到本次 Token 预算上限，任务已在当前断点安全暂停（已完成结果已保留）。可在下方切换为「不设上限」或调高预算上限后继续梳理。',
  weave_budget_already_reached:
    '当前已消耗额度已达到原定上限（已完成进度已保留）。请调高 Token 预算上限或切换为「不设上限」后再继续。',
  user_paused:
    '已手动暂停本次任务，已完成进度与产出已安全保留，可随时从断点继续。',
  interrupted_restart:
    '上次任务因应用重启中断，断点进度已自动保留，可随时从断点继续。',
  emergency_stop:
    '已响应紧急停止指令安全暂停（本机数据未受影响）。解除左下角急停状态后即可继续。',
  emergency_stopped:
    '当前处于全局紧急停止状态，操作已安全拦截（本机数据未受影响）。请先解除急停后再重试。',
  global_stopped:
    '当前处于全局紧急停止状态，操作已安全拦截（本机数据未受影响）。请先解除急停后再重试。',
  user_cancelled:
    '已停止本次任务，已完成的结果与本机数据均已保留。',
  cancelled:
    '本次操作已取消，已完成的数据不受影响。',
  auth_or_quota:
    '模型登录已过期、未开启记忆读取授权或额度不足（本机数据安全）。请前往「设置 → 模型与对话」核对连接与授权后重试。',
  missing_authentication:
    '尚未完成模型登录或凭据已过期（本机数据安全）。请前往「设置 → 模型与对话」重新登录后重试。',
  unauthorized:
    '模型或服务凭据验证未通过（本机数据安全）。请前往「设置 → 模型与对话」核对 API Key 或重新登录后重试。',
  token_expired:
    '登录授权已过期（本机数据安全）。请前往「设置 → 模型与对话」重新登录后继续。',
  invalid_api_key:
    'API Key 无效或权限不足（本机数据安全）。请前往「设置 → 模型与对话 → 内置模型」核对后重试。',
  rate_limited:
    '当前模型请求过于频繁，触发了服务商限流（本机数据与进度已保留）。请稍候片刻再重试。',
  quota_exceeded:
    '当前模型可用额度已用尽（本机数据与进度已保留）。请前往「设置 → 模型与对话」检查额度或切换其他模型后继续。',
  insufficient_quota:
    '当前账号额度不足（本机数据与进度已保留）。请检查模型账号余额或切换其他可用模型后重试。',
  egress_budget_exceeded:
    '已达到本机设定的调用额度上限（本机数据与进度已保留）。请前往「设置 → 模型与对话 → 外部代理」调高上限或开启「不限额度」。',
  network_timeout:
    '连接模型或远端服务超时（本机数据安全）。请检查网络连接或代理设置后重试。',
  timeout:
    '请求等待超时（本机数据安全）。请检查网络或代理状态后重试。',
  timed_out:
    '连接等待超时（本机数据安全）。请检查网络状态后重试。',
  deadline_exceeded:
    '服务响应超时（本机数据安全）。请稍候片刻重试。',
  model_unavailable:
    '当前模型暂不可用（本机采集与检索不受影响）。请前往「设置 → 模型与对话」检查连接状态或切换模型。',
  not_configured:
    '尚未配置可用的 AI 模型（本机采集与检索不受影响）。请前往「设置 → 模型与对话」连接外部代理或内置模型。',
  llm_not_configured:
    '尚未配置可用的 AI 模型（本机采集与检索不受影响）。请前往「设置 → 模型与对话」完成连接。',
  background_not_ready:
    '请先开启本机工作记忆与代理对话开关，再启用记忆读取授权。',
  memory_not_enabled:
    '本机工作记忆尚未开启（数据未受影响）。请先打开工作记忆开关后再试。',
  memory_disabled:
    '本机工作记忆尚未开启（数据未受影响）。请先打开工作记忆开关后再试。',
  core_unavailable:
    '暂时无法连接本机工作服务（本机数据安全）。请稍候片刻重试，如持续出现可重启织记。',
  permission_denied:
    '本机文件或目录访问权限受限（数据未受影响）。请核对系统权限后重试。',
  access_denied:
    '目录或系统权限不足（数据未受影响）。请检查访问权限后重试。',
  not_found:
    '未找到对应的本地记录或目录（数据未受影响）。请刷新页面或核对路径是否已移动。',
  path_not_found:
    '未找到指定的本地文件夹或文件（数据未受影响）。请确认路径是否存在后重试。',
  failed:
    '本次执行遇到异常并已安全中止（已完成的数据与进度已保留）。请核对配置后重试。',
  weave_spawn_failed:
    '后台深度梳理启动受阻（本机数据安全）。请稍候片刻重试，如持续出现可重启织记。',
  sandbox_not_confirmed:
    '外部代理执行环境权限校验未通过（本机数据安全）。请前往「设置 → 模型与对话 → 外部代理」重新检测或核对执行权限后重试。',
};

const TECHNICAL_LEAK_RE =
  /(?:\b(?:ECONNREFUSED|ENOTFOUND|ETIMEDOUT|ECONNRESET|EAI_AGAIN|ERR_NETWORK|ENOENT|EACCES|EPERM|EBUSY|SQLITE_[A-Z_]+|HTTP\s*(?:401|403|404|408|429|500|502|503|504)|status(?:\s+code)?\s*[:=]?\s*(?:401|403|429|500|502|503|504)|Unauthorized|Forbidden|Bad Gateway|Service Unavailable|Gateway Timeout|Too Many Requests|Internal Server Error|Rate limit|insufficient_quota|invalid_api_key|resource_exhausted|SyntaxError|TypeError|ReferenceError|RangeError|JSON\.parse|Unexpected token|serde_json|rusqlite|EOF while parsing|panicked at|os error \d+|failed to fetch|connection refused|timed out|dns error|certificate|self-signed|tls handshake)\b|Traceback \(most recent call last\)|unwrap\(\)|\b(?:llm_error_auto_paused|token_budget_reached|weave_budget_already_reached|auth_or_quota|missing_authentication|network_timeout|model_unavailable|background_not_ready|core_unavailable|user_paused|interrupted_restart|emergency_stop|sandbox_not_confirmed)\b)/i;

export function isRawTechnicalErrorText(text: string): boolean {
  const s = text.trim();
  if (!s) return false;
  if (BARE_SNAKE_CODE_RE.test(s)) return true;
  if (TECHNICAL_LEAK_RE.test(s)) return true;
  if ((s.startsWith('{') && s.endsWith('}')) || (s.startsWith('[') && s.endsWith(']'))) {
    return true;
  }
  // Purely non-CJK long English error strings (e.g. "Error: failed to connect to upstream...")
  if (!CJK_RE.test(s) && /[a-zA-Z]{4,}/.test(s)) return true;
  return false;
}

function tryExtractJsonErrorText(raw: string): { code?: string; message?: string } | null {
  const trimmed = raw.trim();
  if (!trimmed.startsWith('{') || !trimmed.endsWith('}')) return null;
  try {
    const parsed = JSON.parse(trimmed) as Record<string, unknown>;
    const errObj =
      parsed.error && typeof parsed.error === 'object'
        ? (parsed.error as Record<string, unknown>)
        : parsed;
    const code = typeof errObj.code === 'string' ? errObj.code : typeof errObj.type === 'string' ? errObj.type : undefined;
    const message =
      typeof errObj.message === 'string'
        ? errObj.message
        : typeof parsed.message === 'string'
          ? parsed.message
          : undefined;
    if (code || message) return { code, message };
  } catch {
    // ignore invalid JSON
  }
  return null;
}

function matchTechnicalPattern(text: string): string | null {
  const s = text.trim();
  if (!s) return null;

  // Embedded known snake_case tokens
  const snakeMatch = s.match(
    /\b(llm_error_auto_paused|token_budget_reached|weave_budget_already_reached|auth_or_quota|missing_authentication|network_timeout|model_unavailable|background_not_ready|core_unavailable|user_paused|interrupted_restart|emergency_stop|rate_limited|quota_exceeded|insufficient_quota|invalid_api_key|sandbox_not_confirmed)\b/i,
  );
  if (snakeMatch) {
    const hit = KNOWN_UI_ERROR_CODE_MAP[snakeMatch[1].toLowerCase()];
    if (hit) return hit;
  }

  // HTTP 401 / 403 / auth
  if (
    /\b(?:401|403|unauthorized|forbidden|invalid[_\s-]?api[_\s-]?key|authentication\s+failed|auth(?:entication)?\s+error|jwt\s+expired|token\s+expired|oauth\b.*(?:expired|invalid|revoked))\b/i.test(
      s,
    )
  ) {
    return KNOWN_UI_ERROR_CODE_MAP.auth_or_quota;
  }

  // HTTP 429 / rate limit / quota
  if (
    /\b(?:429|too\s+many\s+requests|rate[\s_-]?limit(?:ed)?|quota[\s_-]?exceeded|insufficient[\s_-]?quota|resource[\s_-]?exhausted|billing|credit\s+balance)\b/i.test(
      s,
    )
  ) {
    return KNOWN_UI_ERROR_CODE_MAP.rate_limited;
  }

  // HTTP 5xx / upstream overloaded
  if (
    /\b(?:500|502|503|504|bad\s+gateway|service\s+unavailable|gateway\s+timeout|internal\s+server\s+error|overloaded(?:_error)?)\b/i.test(
      s,
    )
  ) {
    return '上游模型或远端服务暂时繁忙（本机数据与进度已安全保留）。请稍候片刻重试。';
  }

  // Timeout
  if (/\b(?:ETIMEDOUT|timed?\s*out|timeout|deadline[\s_-]?exceeded)\b/i.test(s)) {
    return KNOWN_UI_ERROR_CODE_MAP.network_timeout;
  }

  // Network / proxy / DNS / TLS / connection refused
  if (
    /\b(?:ECONNREFUSED|ENOTFOUND|ECONNRESET|EAI_AGAIN|ERR_NETWORK|failed\s+to\s+fetch|network\s+error|connection\s+refused|connection\s+reset|dns\s+error|tls\s+handshake|certificate|proxy\s+error|unable\s+to\s+connect)\b/i.test(
      s,
    )
  ) {
    return '网络连接或本地代理暂时异常（本机数据安全）。请检查网络与代理设置后重试。';
  }

  // SQLite / database busy or locked
  if (/\b(?:SQLITE_[A-Z_]+|database\s+is\s+locked|database\s+is\s+busy|rusqlite)\b/i.test(s)) {
    return '本机资料库正在执行后台写入（数据安全无损）。请稍候 1–2 秒后重试。';
  }

  // Malformed JSON / serde / syntax parse
  if (
    /\b(?:SyntaxError|Unexpected\s+token|JSON\.parse|serde_json|EOF\s+while\s+parsing|invalid\s+json|malformed\s+json)\b/i.test(
      s,
    )
  ) {
    return '模型或服务返回了格式异常的结果（本机数据安全）。请重试一次，如反复出现可切换模型后再试。';
  }

  // Local file missing / locked / permission denied
  if (/\b(?:ENOENT|os\s+error\s+2)\b/i.test(s)) {
    return KNOWN_UI_ERROR_CODE_MAP.path_not_found;
  }
  if (/\b(?:EACCES|EPERM|os\s+error\s+5)\b/i.test(s)) {
    return KNOWN_UI_ERROR_CODE_MAP.permission_denied;
  }
  if (/\b(?:EBUSY|os\s+error\s+32|being\s+used\s+by\s+another\s+process)\b/i.test(s)) {
    return '目标文件正被其他程序占用（本机数据安全）。请关闭占用该文件的软件后重试。';
  }

  // Internal panic / Python traceback / JS runtime error
  if (
    /(?:Traceback\s+\(most\s+recent\s+call\s+last\)|unwrap\(\)|\b(?:panicked\s+at|TypeError|ReferenceError|RangeError)\b)/i.test(
      s,
    )
  ) {
    return '程序执行时遇到意外中断（本机数据已安全保存）。请重试一次，若持续出现可重启织记。';
  }

  return null;
}

function sanitizeLegacySettingsBreadcrumbs(text: string): string {
  return text
    .replace(/AI\s*模型与代理/g, '模型与对话')
    .replace(/设置\s*(?:→|->)\s*记忆与数据/g, '设置 → 记忆与资料')
    .replace(/设置\s*(?:→|->)\s*个人与提醒/g, '设置 → 个人与偏好');
}

export function humanizeUiError(
  input: unknown,
  fallback = '操作暂未完成（本机数据安全），请稍后重试或检查相关配置。',
): string {
  let code = '';
  let rawMessage = '';

  if (typeof input === 'string') {
    rawMessage = input.trim();
  } else if (input instanceof Error) {
    rawMessage = (input.message || '').trim();
    const maybeCode = (input as { code?: unknown }).code;
    if (typeof maybeCode === 'string') code = maybeCode.trim();
  } else if (input && typeof input === 'object') {
    const rec = input as Record<string, unknown>;
    if (typeof rec.code === 'string') code = rec.code.trim();
    if (typeof rec.message === 'string') rawMessage = rec.message.trim();
    else if (typeof rec.error === 'string') rawMessage = rec.error.trim();
  }

  // Unwrap JSON error blobs if present
  if (rawMessage) {
    const unwrapped = tryExtractJsonErrorText(rawMessage);
    if (unwrapped) {
      if (unwrapped.code && !code) code = unwrapped.code.trim();
      if (unwrapped.message) rawMessage = unwrapped.message.trim();
    }
  }

  // 1. If message is already clean Chinese with zero technical leaks, preserve it verbatim
  //    (normalizing any legacy/stale Settings breadcrumbs defensively).
  if (rawMessage && CJK_RE.test(rawMessage) && !isRawTechnicalErrorText(rawMessage)) {
    return sanitizeLegacySettingsBreadcrumbs(rawMessage);
  }

  // 2. If rawMessage itself is a known bare snake_case code, translate it directly
  if (rawMessage && BARE_SNAKE_CODE_RE.test(rawMessage)) {
    const byMsgCode = KNOWN_UI_ERROR_CODE_MAP[rawMessage.toLowerCase()];
    if (byMsgCode) return byMsgCode;
  }

  // 3. Match technical patterns inside rawMessage first (more specific than generic wrapper codes)
  if (rawMessage) {
    const matched = matchTechnicalPattern(rawMessage);
    if (matched) return matched;
  }

  // 4. Match explicit error code
  if (code) {
    const byCode = KNOWN_UI_ERROR_CODE_MAP[code.toLowerCase()];
    if (byCode) return byCode;
  }

  // 5. If rawMessage had Chinese mixed with minor non-fatal words not matched above, return cleaned fallback if technical, else rawMessage
  if (rawMessage && !isRawTechnicalErrorText(rawMessage)) {
    return rawMessage;
  }

  return fallback;
}
