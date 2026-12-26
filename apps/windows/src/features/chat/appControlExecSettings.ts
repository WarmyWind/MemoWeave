import { request, type ExternalBackend } from '../../bridge';
import { setExternalAgentsCache } from '../../lib/settingsCache';
import { harnessLabel, normalizeReasoning, reasoningLabel, SUPPORTED_EXTERNAL_BACKENDS } from '../settings/harnesses';
import { cardSummaryText, type AppControlExecResult } from './appControlExec';
import type { AppControlCardData, AppControlHost, AppControlIntent, StatusRowItem } from './appControlTypes';

export type SettingsControlIntent = Extract<
  AppControlIntent,
  | { kind: 'model_inspect' }
  | { kind: 'harness_scan' }
  | { kind: 'provider_switch' }
  | { kind: 'external_memory_consent' }
  | { kind: 'model_probe' }
  | { kind: 'open_settings' }
  | { kind: 'navigate' }
>;

const probeDiagnostics: Record<string, { cause: string; steps: string[] }> = {
  connection_failed: {
    cause: '无法连接到目标模型端点（常见原因：本地服务未启动、端口被占用/不匹配，或网络代理阻断）。',
    steps: [
      '确认本地模型服务（Ollama / LM Studio / llama.cpp / vLLM）已运行并监听在所填端口。',
      '在浏览器或终端访问 `<endpoint>/models` 核对端口是否返回 HTTP 200。',
      '如使用外部 HTTPS API，请检查网络连接与系统代理设置，然后点击下方「前往模型设置」重新测试。',
    ],
  },
  timeout: {
    cause: '模型服务连接超时，端点在规定时间内未响应。',
    steps: [
      '检查本地模型是否正在加载权重（首次加载大模型可能耗时较长）。',
      '检查目标 API 地址拼写、代理或防火墙规则后重试连接测试。',
    ],
  },
  unauthorized: {
    cause: 'API 密钥验证未通过（HTTP 401）。',
    steps: [
      '前往「设置 → 模型与对话 → 内置模型」重新填入有效的 API Key 并点击保存。',
      '确认密钥未过期且与所选提供方协议（OpenAI 兼容 / Anthropic）一致。',
    ],
  },
  model_not_found: {
    cause: '服务端找不到你配置的模型 ID（HTTP 404）。',
    steps: [
      '核对模型 ID 拼写是否与服务端已拉取/开通的模型名完全一致。',
      '如使用 Ollama，先运行 `ollama list` 核对准确模型名称。',
    ],
  },
  invalid_configuration: {
    cause: '模型端点地址或模型名称格式不完整。',
    steps: [
      '本地服务请使用 `http://127.0.0.1:<端口>/v1` 格式；外部服务请使用 `https://...`。',
      '补全模型 ID 并保存配置后再测试连接。',
    ],
  },
};

export async function executeSettingsAndModelControl(
  intent: SettingsControlIntent,
  host: AppControlHost,
): Promise<AppControlExecResult> {
  switch (intent.kind) {
    case 'model_inspect':
    case 'harness_scan': {
      if (intent.kind === 'harness_scan') {
        const scanned = await request({ kind: 'scan_external_agents' }).catch(() => null);
        if (scanned?.kind === 'external_agents') setExternalAgentsCache(scanned);
      }
      const [sel, ext, llm, bi, agSet] = await Promise.all([
        request({ kind: 'get_agent_selection' }).catch(() => null),
        request({ kind: 'get_external_agents' }).catch(() => null),
        request({ kind: 'get_llm_settings' }).catch(() => null),
        request({ kind: 'get_builtin_agent_status' }).catch(() => null),
        request({ kind: 'get_agent_settings' }).catch(() => null),
      ]);
      if (ext?.kind === 'external_agents') setExternalAgentsCache(ext);
      const agents = ext?.kind === 'external_agents' ? (ext.snapshot?.agents ?? []) : [];
      const llmChoice = llm?.kind === 'llm_settings' ? llm.settings.choice : null;
      const biReady = bi?.kind === 'builtin_agent_status' ? bi.ready : false;
      const biModel = bi?.kind === 'builtin_agent_status' ? bi.model : null;
      const extSet = agSet?.kind === 'agent_settings' ? agSet.settings : null;

      let activeLabel = '内置对话助手';
      let activeBackend: 'builtin_pi' | ExternalBackend = 'builtin_pi';
      let activeReasoning = '';
      let ready = false;
      if (sel?.kind === 'agent_selection') {
        ready = sel.ready;
        const c = sel.selection.choice;
        activeBackend = c.backend;
        if (c.backend !== 'builtin_pi') {
          activeReasoning = normalizeReasoning(c.binding.reasoning);
          activeLabel = `${harnessLabel(c.backend)} · ${c.binding.model}${activeReasoning ? ` · ${activeReasoning}` : ''}`;
        } else if (biModel) {
          activeLabel = `内置对话助手 · ${biModel}`;
        }
      }

      const rows: StatusRowItem[] = [
        {
          label: '当前会话代理',
          value: ready
            ? `${activeLabel}（已就绪）`
            : activeBackend === 'builtin_pi'
              ? `${activeLabel}（尚未配置内置模型）`
              : `${activeLabel}（待启用或核对）`,
          tone: ready ? 'ok' : 'warn',
        },
        {
          label: '内置对话模型',
          value: llmChoice
            ? `${llmChoice.endpoint} · ${llmChoice.model}${biReady ? '（可用）' : '（待核对）'}`
            : '未配置（可连接本机 Ollama / LM Studio 或外部 API）',
          tone: llmChoice && biReady ? 'ok' : 'warn',
          actionLabel: llmChoice ? '管理' : '去配置',
          settingsTarget: 'model',
        },
      ];

      if (activeBackend !== 'builtin_pi' && activeReasoning) {
        rows.push({ label: '思考深度', value: reasoningLabel(activeReasoning), tone: 'ok' });
      }
      if (activeBackend !== 'builtin_pi' && extSet) {
        rows.push({
          label: '外部代理权限',
          value: `对话${extSet.enabled ? '已开启' : '未开启'} · 本机记忆读取${extSet.background_enabled ? '已允许' : '未允许'}`,
          tone: extSet.enabled && extSet.background_enabled ? 'ok' : 'warn',
        });
      }

      for (const hid of SUPPORTED_EXTERNAL_BACKENDS) {
        const displayName = harnessLabel(hid);
        const hit = agents.find(a => a.id === hid);
        const activeBinding = sel?.kind === 'agent_selection' && sel.selection.choice.backend === hid ? sel.selection.choice.binding : null;
        if (hit) {
          const prov = activeBinding?.provider || hit.provider || '';
          const mod = activeBinding?.model || hit.model || '可用';
          const rTag = activeBinding?.reasoning ? ` · ${normalizeReasoning(activeBinding.reasoning)}` : '';
          rows.push({
            label: `${displayName}${hit.version ? ` v${hit.version}` : ''}`,
            value: hit.readonly_query
              ? `${prov} / ${mod}${rTag}${activeBackend === hid ? '（当前生效）' : '（已检测到）'}`.replace(/^\s*\/\s*/, '')
              : hit.installed
                ? `已安装 · 需核对 (${hit.code})`
                : '未检测到安装',
            tone: hit.readonly_query ? 'ok' : hit.installed ? 'warn' : 'neutral',
          });
        } else {
          rows.push({
            label: displayName,
            value: activeBackend === hid ? `${activeLabel}（当前已选）` : '尚未扫描（点击下方「重新扫描外部代理」检测）',
            tone: activeBackend === hid ? (ready ? 'ok' : 'warn') : 'neutral',
          });
        }
      }

      const summary =
        activeBackend === 'builtin_pi'
          ? ready
            ? `当前正在使用「${activeLabel}」，可直接开展问答、工具调用与本地控制。`
            : '当前选中「内置对话助手」，尚未配置本地或外部 API 模型；你可在此直接扫描并切换至已安装的 Codex / Antigravity CLI / Pi CLI / Hermes Agent，或前往设置配置内置模型。'
          : `当前正在使用外部代理「${activeLabel}」（${ready ? '已就绪' : '待核对或启用'}）。`;

      const card: AppControlCardData = {
        card: 'model_overview',
        title: intent.kind === 'harness_scan' ? '本机外部代理扫描结果' : '当前模型与外部代理状态',
        activeLabel,
        ready,
        agents,
        summary,
        rows,
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'provider_switch': {
      const sel = await request({ kind: 'get_agent_selection' });
      if (sel.kind !== 'agent_selection') throw Error('未能读取当前会话代理。');
      let hash: string | null = null;
      if (intent.backend !== 'builtin_pi') {
        let ext = await request({ kind: 'get_external_agents' }).catch(() => null);
        let found = ext?.kind === 'external_agents' ? ext.snapshot?.agents.find(a => a.id === intent.backend) : undefined;
        if (!found?.readonly_query) {
          ext = await request({ kind: 'scan_external_agents' }).catch(() => null);
          if (ext?.kind === 'external_agents') setExternalAgentsCache(ext);
          found = ext?.kind === 'external_agents' ? ext.snapshot?.agents.find(a => a.id === intent.backend) : undefined;
        }
        hash = found?.readonly_query ? found.executable_sha256 : null;
        if (!hash) {
          const name = harnessLabel(intent.backend);
          const card: AppControlCardData = {
            card: 'receipt',
            domain: 'model',
            title: `无法切换至 ${name}`,
            statusLabel: '未就绪',
            tone: 'warn',
            summary: `本机尚未检测到可用的 ${name} 配置或登录态（${found?.code || 'not_installed'}）。请先在设置中核对安装与登录状态。`,
            ctaLabel: '前往模型与对话设置',
            ctaSettingsTarget: 'external_agents',
          };
          return { card, summary: cardSummaryText(card) };
        }
      }
      await request({
        kind: 'select_agent',
        expected_revision: sel.selection.revision,
        backend: intent.backend,
        candidate_sha256: hash,
      });
      if (intent.backend !== 'builtin_pi') {
        const curSet = await request({ kind: 'get_agent_settings' }).catch(() => null);
        if (curSet?.kind === 'agent_settings' && !curSet.settings.enabled) {
          await request({ kind: 'set_agent_settings', enabled: true, expected_policy: curSet.settings.policy_revision }).catch(() => {});
        }
      }
      host.onAgentSwitched();
      await host.onRefreshStatus();
      const label = intent.backend === 'builtin_pi' ? '内置对话助手' : harnessLabel(intent.backend);
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'model',
        title: `已切换对话代理为「${label}」`,
        statusLabel: '已生效',
        tone: 'ok',
        summary: `当前会话与后续新提问已切换至「${label}」并启用对话权限。`,
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'external_memory_consent': {
      const cur = await request({ kind: 'get_agent_settings' }).catch(() => null);
      const curOn = cur?.kind === 'agent_settings' ? cur.settings.background_enabled : false;
      const card: AppControlCardData = {
        card: 'confirm_toggle',
        actionKind: intent.enabled ? 'external_memory_enable' : 'external_memory_disable',
        title: intent.enabled ? '允许外部代理读取本机记忆' : '关闭外部代理读取本机记忆',
        description: intent.enabled
          ? '开启后，外部代理（Codex / Antigravity CLI / Pi CLI / Hermes Agent）可按检索结果读取你的本机工作记忆与导入资料来回答问题。'
          : '关闭后，外部代理仅接收你的当前问题与手动附加的临时文件，不再自动检索长期工作记忆。',
        currentState: `当前状态：${curOn ? '已允许' : '未允许'}`,
        confirmLabel: intent.enabled ? '确认允许读取本机记忆' : '确认关闭记忆访问',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'model_probe': {
      const sel = await request({ kind: 'get_agent_selection' });
      if (sel.kind === 'agent_selection' && sel.selection.choice.backend !== 'builtin_pi') {
        const choice = sel.selection.choice;
        const name = harnessLabel(choice.backend);
        const card: AppControlCardData = {
          card: 'receipt',
          domain: 'model',
          title: `${name} 连接诊断结果`,
          statusLabel: sel.ready ? '连接正常' : '连接待核对',
          tone: sel.ready ? 'ok' : 'warn',
          summary: sel.ready
            ? `${name}（${choice.binding.provider} / ${choice.binding.model}）已完成本机协议校验且对话权限已启用。`
            : `${name} 当前尚未就绪（状态：${sel.configuration_state}）。`,
          steps: sel.ready
            ? undefined
            : [
                `在终端运行 ${choice.backend === 'agy' ? 'agy --version 与 agy login' : choice.backend === 'pi' ? 'pi --version 与 pi auth login google-ai-ultra（或 pi 内 /login）' : choice.backend === 'hermes' ? 'hermes --version 与 hermes status' : 'codex --version 并核对 ~/.codex/config.toml'} 检查登录与配置。`,
                '点击上方模型胶囊中的「一键检测」或「立即启用」完成环境核对。',
              ],
          ctaLabel: '前往模型与对话设置',
          ctaSettingsTarget: 'external_agents',
        };
        return { card, summary: cardSummaryText(card) };
      }
      const llm = await request({ kind: 'get_llm_settings' });
      if (llm.kind !== 'llm_settings' || !llm.settings.choice) {
        const card: AppControlCardData = {
          card: 'receipt',
          domain: 'model',
          title: '内置对话助手尚未配置模型',
          statusLabel: '未配置',
          tone: 'warn',
          summary: '你尚未为内置对话助手填写本地模型服务（如 Ollama / LM Studio）或外部 API 地址。',
          steps: [
            '点击下方「前往模型设置」，选择「连接本机模型服务」或「外部模型服务 (API)」。',
            '填写 API 地址（例如 http://127.0.0.1:11434/v1）与模型 ID 后保存并测试。',
          ],
          ctaLabel: '前往模型设置',
          ctaSettingsTarget: 'builtin_llm',
        };
        return { card, summary: cardSummaryText(card) };
      }
      const choice = llm.settings.choice;
      const probe = await request({ kind: 'probe_llm_connection', expected_revision: llm.settings.revision });
      if (probe.kind !== 'llm_connection_probe') throw Error('连接测试回执无法核对。');
      const ok = probe.result.state === 'connected';
      const code = probe.result.code || 'connection_failed';
      const diag = probeDiagnostics[code] ?? probeDiagnostics.connection_failed;
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'model',
        title: ok ? '内置模型连接测试通过' : `模型连接失败（${code}）`,
        statusLabel: ok ? `正常 · ${probe.elapsed_ms}ms` : '连接待核对',
        tone: ok ? 'ok' : 'warn',
        summary: ok
          ? `已成功连通 ${choice.endpoint}（模型：${choice.model}），响应耗时 ${probe.elapsed_ms}ms。`
          : `测试端点 ${choice.endpoint}（模型：${choice.model}）失败。${diag.cause}`,
        rows: [
          { label: '目标端点', value: choice.endpoint, tone: ok ? 'ok' : 'warn' },
          { label: '模型 ID', value: choice.model || '未填写', tone: 'neutral' },
          { label: '错误代码', value: ok ? '无' : code, tone: ok ? 'ok' : 'warn' },
        ],
        steps: ok ? undefined : diag.steps,
        ctaLabel: '前往模型与对话设置',
        ctaSettingsTarget: 'builtin_llm',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'open_settings': {
      host.onSettings(intent.target);
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'nav',
        title: `已打开「设置 → ${intent.label}」`,
        statusLabel: '已跳转',
        tone: 'ok',
        summary: `已直接为你切换至「设置 → ${intent.label}」页面。`,
        ctaLabel: `再次打开${intent.label}`,
        ctaSettingsTarget: intent.target,
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'navigate': {
      host.onNavigate(intent.target);
      const label = intent.target === 'timeline' ? '时间线' : intent.target === 'people' ? '人物档案' : '知识图谱';
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'nav',
        title: `已打开「${label}」`,
        statusLabel: '已跳转',
        tone: 'ok',
        summary: `已为你切换至${label}视图。`,
        ctaLabel: `前往${label}`,
        ctaNavigate: intent.target,
      };
      return { card, summary: cardSummaryText(card) };
    }
  }
}
