/**
 * Zero-server Cloudflare Worker relay for MemoWeave in-app user feedback.
 *
 * Deploy free on Cloudflare Workers (100,000 requests/day free tier):
 *   1. cd tools/feedback-worker
 *   2. npx wrangler secret put GITHUB_TOKEN   (Fine-grained PAT with Issues: Read & Write on WarmyWind/MemoWeave)
 *   3. npx wrangler deploy
 *
 * No GitHub token ever touches the open-source Desktop or Android client.
 */

const ALLOWED_CATEGORIES = {
  bug: { label: 'bug', tag: '[问题反馈]' },
  ux: { label: 'ux', tag: '[体验优化]' },
  feature: { label: 'enhancement', tag: '[功能建议]' },
  sync: { label: 'perception-sync', tag: '[感知与同步]' },
};

const ipBucket = new Map();
const RATE_WINDOW_MS = 10 * 60 * 1000;
const RATE_MAX_PER_WINDOW = 5;

function corsHeaders(origin) {
  return {
    'Access-Control-Allow-Origin': origin || '*',
    'Access-Control-Allow-Methods': 'POST, OPTIONS',
    'Access-Control-Allow-Headers': 'Content-Type',
    'Content-Type': 'application/json; charset=utf-8',
  };
}

function isRateLimited(ip) {
  const now = Date.now();
  const list = (ipBucket.get(ip) || []).filter(ts => now - ts < RATE_WINDOW_MS);
  if (list.length >= RATE_MAX_PER_WINDOW) {
    ipBucket.set(ip, list);
    return true;
  }
  list.push(now);
  ipBucket.set(ip, list);
  return false;
}

function cleanText(raw, maxLen) {
  return String(raw || '').replace(/\r\n/g, '\n').trim().slice(0, maxLen);
}

export default {
  async fetch(request, env) {
    const origin = request.headers.get('Origin') || '*';
    if (request.method === 'OPTIONS') {
      return new Response(null, { status: 204, headers: corsHeaders(origin) });
    }
    if (request.method !== 'POST') {
      return new Response(JSON.stringify({ ok: false, error: 'Method not allowed' }), {
        status: 405,
        headers: corsHeaders(origin),
      });
    }

    const clientIp = request.headers.get('CF-Connecting-IP') || 'unknown';
    if (isRateLimited(clientIp)) {
      return new Response(JSON.stringify({ ok: false, error: '提交过于频繁，请稍后再试。' }), {
        status: 429,
        headers: corsHeaders(origin),
      });
    }

    let payload;
    try {
      payload = await request.json();
    } catch {
      return new Response(JSON.stringify({ ok: false, error: '无效的 JSON 请求体。' }), {
        status: 400,
        headers: corsHeaders(origin),
      });
    }

    const catKey = ALLOWED_CATEGORIES[payload.category] ? payload.category : 'ux';
    const cat = ALLOWED_CATEGORIES[catKey];
    const title = cleanText(payload.title, 120);
    const description = cleanText(payload.description, 4000);
    const contact = cleanText(payload.contact, 120);
    const diagnostics = cleanText(payload.diagnostics, 2000);
    const appVersion = cleanText(payload.app_version, 40);
    const platform = cleanText(payload.platform, 40);

    if (title.length < 2 || description.length < 4) {
      return new Response(JSON.stringify({ ok: false, error: '请填写反馈标题与简要描述。' }), {
        status: 400,
        headers: corsHeaders(origin),
      });
    }

    const repo = env.GITHUB_REPO || 'WarmyWind/MemoWeave';
    const token = (env.GITHUB_TOKEN || '').trim();
    if (!token) {
      return new Response(JSON.stringify({ ok: false, error: '服务端尚未配置 GITHUB_TOKEN。' }), {
        status: 503,
        headers: corsHeaders(origin),
      });
    }

    const bodyLines = [
      `## 用户反馈内容`,
      description,
      '',
    ];
    if (contact) {
      bodyLines.push(`**联系称呼（用户自愿提供）**：${contact}`, '');
    }
    if (diagnostics) {
      bodyLines.push('## 脱敏运行环境', '```text', diagnostics, '```', '');
    } else if (appVersion || platform) {
      bodyLines.push(`> 来源：MemoWeave ${platform} ${appVersion}`.trim(), '');
    }
    bodyLines.push('_通过织记应用内无服务器反馈通道提交_');

    const ghResp = await fetch(`https://api.github.com/repos/${repo}/issues`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${token}`,
        Accept: 'application/vnd.github+json',
        'Content-Type': 'application/json',
        'User-Agent': 'MemoWeave-Feedback-Worker/1.0',
        'X-GitHub-Api-Version': '2022-11-28',
      },
      body: JSON.stringify({
        title: `${cat.tag} ${title}`,
        body: bodyLines.join('\n'),
        labels: ['user-feedback', cat.label],
      }),
    });

    if (!ghResp.ok) {
      return new Response(
        JSON.stringify({ ok: false, error: `GitHub Issues 接口返回 HTTP ${ghResp.status}` }),
        { status: 502, headers: corsHeaders(origin) },
      );
    }

    const created = await ghResp.json();
    return new Response(
      JSON.stringify({
        ok: true,
        issue_number: created.number,
        issue_url: created.html_url,
      }),
      { status: 201, headers: corsHeaders(origin) },
    );
  },
};
