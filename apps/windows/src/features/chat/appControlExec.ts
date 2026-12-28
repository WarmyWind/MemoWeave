import { request } from '../../bridge';
import {
  appearancePalettes,
  clampFontSizePx,
  FONT_SIZE_DEFAULT_PX,
  fontSizePresets,
  resolvedAppearanceMode,
  saveAppearance,
} from '../appearance/appearance';
import type { AppControlCardData, AppControlHost, AppControlIntent, StatusRowItem } from './appControlTypes';
import { executeAppControlExtra } from './appControlExecExtra';

export type AppControlExecResult = {
  card: AppControlCardData;
  summary: string;
};

function modeLabel(mode: 'light' | 'dark' | 'system'): string {
  return mode === 'light' ? '浅色模式' : mode === 'dark' ? '深色模式' : '跟随系统';
}

function paletteLabel(primary: string): string {
  return appearancePalettes.find(p => p.primary.toUpperCase() === primary.toUpperCase())?.label ?? primary;
}

export function cardSummaryText(card: AppControlCardData): string {
  switch (card.card) {
    case 'receipt':
      return `${card.title}（${card.statusLabel}）：${card.summary}`;
    case 'confirm_toggle':
      return card.applied ? `${card.title}：${card.appliedText || '已生效'}` : `${card.title}：${card.description}`;
    case 'owner_for_todos':
      return card.savedName ? `已设置称呼为「${card.savedName}」` : card.description;
    case 'todos_list': {
      const n = card.tasks.length + card.candidates.length;
      return n ? `共 ${n} 项待办/候选事项` : '当前暂无未完成待办';
    }
    case 'notifications':
      return card.markedRead ? '已将所有未读通知标为已读' : `当前未读通知 ${card.unreadCount} 条`;
    case 'capture_overview':
      return `${card.title}：主动感知${card.proactiveEnabled ? '已开启' : '未开启'}，麦克风 ${card.microphones.length} 个`;
    case 'window_picker':
      return card.startedLabel ? `已开启窗口感知：${card.startedLabel}` : `检测到 ${card.windows.length} 个可采集窗口`;
    case 'phone_qr':
      return `手机局域网监听已开启（${card.listener}），已生成配对二维码`;
    case 'import_picker':
      return card.importedNames?.length ? `已导入 ${card.importedNames.join('、')}` : '请选择要导入记忆库的本地文件或文件夹';
    case 'model_overview':
      return `当前代理：${card.activeLabel}（${card.ready ? '已就绪' : '待核对'}）`;
    case 'memory_search':
      return `检索「${card.query}」：命中 ${card.results.evidence.length} 条原文、${card.results.events.length} 条记录`;
    case 'person_verify':
      return card.confirmedName ? `已确认人物：${card.confirmedName}` : `人物「${card.queryName}」核对结果（${card.matches.length} 条）`;
    case 'offline_memory_fallback': {
      const hits =
        card.results.evidence.length +
        card.results.events.length +
        card.results.tasks.length +
        card.graphNodes.length;
      return `本机记忆检索线索「${card.query}」：命中 ${hits} 条记忆线索`;
    }
  }
}

export async function executeAppControl(
  intent: AppControlIntent,
  host: AppControlHost,
): Promise<AppControlExecResult> {
  switch (intent.kind) {
    case 'emergency_stop': {
      const res = await request({ kind: 'emergency_stop' });
      await host.onRefreshStatus();
      const confirmed = res.kind === 'global_control' ? res.control.local_confirmed : true;
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'safety',
        title: '紧急停止全部采集',
        statusLabel: confirmed ? '已急停生效' : '急停已下发',
        tone: 'warn',
        summary: '已立即停止所有本机麦克风、主动人声感知、窗口文字采集、手机采集授权与后台任务。需要恢复时对我说「恢复后台与新工作」即可。',
        rows: [
          { label: '本机采集与后台', value: '已全部停止', tone: 'warn' },
          { label: '数据安全', value: '已保存的历史记录保持不变', tone: 'ok' },
        ],
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'resume_global_work': {
      const g = await request({ kind: 'get_global_control' });
      if (g.kind === 'global_control' && g.control.blocked) {
        await request({ kind: 'resume_global_work', expected_version: g.control.version });
      }
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'safety',
        title: '恢复后台与新工作',
        statusLabel: '已恢复',
        tone: 'ok',
        summary: '已解除全局紧急停止状态，后台工作许可已恢复。各采集来源保持待机，可随时按需重新开启。',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'pause_capture': {
      await request({ kind: 'pause_all_capture' });
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: '暂停全部采集',
        statusLabel: '已暂停',
        tone: 'warn',
        summary: '已向本机麦克风、窗口感知与已授权手机发出统一暂停请求。需要继续时对我说「恢复采集」。',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'resume_capture': {
      const cur = await request({ kind: 'get_capture_control' });
      if (cur.kind === 'capture_control' && cur.control.paused) {
        await request({ kind: 'resume_paused_capture', expected_version: cur.control.version });
      }
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: '恢复采集',
        statusLabel: '已恢复',
        tone: 'ok',
        summary: '已恢复先前暂停的采集来源。',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'appearance_inspect': {
      const cur = host.appearance;
      const eff = resolvedAppearanceMode(cur.mode);
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'appearance',
        title: '当前外观主题设置',
        statusLabel: modeLabel(cur.mode),
        tone: 'info',
        summary: `当前主题为「${modeLabel(cur.mode)}」（实际显示：${eff === 'dark' ? '深色' : '浅色'}），主题配色为「${paletteLabel(cur.primary)}」。可直接对我说「切换到浅色模式」「切换到深色模式」或「把主题配色改成松石青」。`,
        rows: [
          { label: '明暗模式', value: `${modeLabel(cur.mode)}${cur.mode === 'system' ? `（当前 ${eff === 'dark' ? '深色' : '浅色'}）` : ''}`, tone: 'ok' },
          { label: '主题配色', value: paletteLabel(cur.primary), tone: 'ok' },
          { label: '界面字号', value: `${cur.font_size_px ?? 14}px`, tone: 'ok' },
        ],
        ctaLabel: '打开外观设置',
        ctaSettingsTarget: 'appearance',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'appearance_set_mode': {
      const next = { ...host.appearance, mode: intent.mode };
      saveAppearance(next);
      host.onAppearance(next);
      const eff = resolvedAppearanceMode(next.mode);
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'appearance',
        title: `外观已切换为${modeLabel(next.mode)}`,
        statusLabel: '已生效',
        tone: 'ok',
        summary: `已实时应用「${modeLabel(next.mode)}」并持久化保存（当前显示：${eff === 'dark' ? '深色' : '浅色'}）。`,
        rows: [
          { label: '明暗模式', value: modeLabel(next.mode), tone: 'ok' },
          { label: '主题配色', value: paletteLabel(next.primary), tone: 'neutral' },
        ],
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'appearance_set_accent': {
      const found = appearancePalettes.find(p => p.label === intent.accentName) ?? appearancePalettes[0];
      const next = { ...host.appearance, primary: found.primary, secondary: found.secondary };
      saveAppearance(next);
      host.onAppearance(next);
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'appearance',
        title: `主题配色已更新为「${found.label}」`,
        statusLabel: '已生效',
        tone: 'ok',
        summary: `已实时切换主题主色为「${found.label}」（${found.primary}）并同步保存至外观设置。`,
        rows: [
          { label: '当前配色', value: `${found.label} (${found.primary})`, tone: 'ok' },
          { label: '明暗模式', value: modeLabel(next.mode), tone: 'neutral' },
        ],
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'appearance_set_font_size': {
      const prevPx = clampFontSizePx(host.appearance.font_size_px);
      const targetPx = intent.resetDefault
        ? FONT_SIZE_DEFAULT_PX
        : typeof intent.fontSizePx === 'number'
          ? clampFontSizePx(intent.fontSizePx)
          : clampFontSizePx(prevPx + (intent.deltaPx ?? 0));
      const matchedPreset = intent.presetLabel ?? fontSizePresets.find(p => p.px === targetPx)?.label;
      const next = { ...host.appearance, font_size_px: targetPx };
      saveAppearance(next);
      host.onAppearance(next);
      const scalePct = Math.round((targetPx / FONT_SIZE_DEFAULT_PX) * 100);
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'appearance',
        title: `界面字号已调整为 ${targetPx}px`,
        statusLabel: '已生效',
        tone: 'ok',
        summary: `已实时应用${matchedPreset ? `「${matchedPreset} (${targetPx}px)」` : ` ${targetPx}px `}（比例 ${scalePct}%）并自动保存。`,
        rows: [
          { label: '界面字号', value: `${targetPx}px${matchedPreset ? ` · ${matchedPreset}` : ''}`, tone: 'ok' },
          { label: '缩放比例', value: `${scalePct}%`, tone: 'neutral' },
        ],
        ctaLabel: '前往外观与字号',
        ctaSettingsTarget: 'font_size',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'owner_inspect': {
      const p = await request({ kind: 'get_owner_profile' });
      const name = p.kind === 'owner_profile' ? p.profile.display_name : null;
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'profile',
        title: '你的称呼设置',
        statusLabel: name ? name : '尚未设置',
        tone: name ? 'ok' : 'warn',
        summary: name ? `当前称呼为「${name}」，用于识别会议与资料中交办给你的个人待办。` : '尚未设置称呼。直接对我说「把我的称呼改成xxx」即可立即保存。',
        ctaLabel: '前往个人与偏好',
        ctaSettingsTarget: 'owner',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'owner_set': {
      const cur = await request({ kind: 'get_owner_profile' });
      if (cur.kind !== 'owner_profile') throw Error('未能读取当前称呼配置。');
      const updated = await request({
        kind: 'set_owner_profile',
        display_name: intent.name,
        expected_revision: cur.profile.revision,
        expected_policy: cur.profile.policy_revision,
      });
      await host.onRefreshStatus();
      const saved = updated.kind === 'owner_profile' ? (updated.profile.display_name || intent.name) : intent.name;
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'profile',
        title: `称呼已更新为「${saved}」`,
        statusLabel: '已生效',
        tone: 'ok',
        summary: `你的称呼已持久化保存为「${saved}」，后续查询个人待办与交办线索将立即按此称呼筛选。`,
        rows: [{ label: '当前称呼', value: saved, tone: 'ok' }],
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'todos_check': {
      const mem = await request({ kind: 'get_memory_settings' });
      if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
        const card: AppControlCardData = {
          card: 'confirm_toggle',
          actionKind: 'memory_enable',
          title: '查看待办需先开启本机工作记忆',
          description: '开启本机工作记忆后，织记才能检索已导入资料和语音记录中的个人待办与交办线索。所有数据仅保存在本机加密库中。',
          currentState: '本机工作记忆：未开启',
          confirmLabel: '立即开启本机工作记忆',
        };
        return { card, summary: cardSummaryText(card) };
      }
      const owner = await request({ kind: 'get_owner_profile' }).catch(() => null);
      const ownerName = owner?.kind === 'owner_profile' ? owner.profile.display_name : null;
      if (!ownerName) {
        const card: AppControlCardData = {
          card: 'owner_for_todos',
          title: '设置你的称呼并查看待办',
          description: '织记需要根据你的称呼（如“陈星河”）从会议与资料中筛选指派给你的待办事项。请直接在此输入并保存，无需跳转设置页。',
        };
        return { card, summary: cardSummaryText(card) };
      }
      const q = await request({ kind: 'get_work_queue', task_after: null, candidate_after: null });
      if (q.kind !== 'work_queue') throw Error('未能读取当前待办列表。');
      const card: AppControlCardData = {
        card: 'todos_list',
        title: '今日待办与交办线索',
        ownerName,
        tasks: q.tasks
          .filter(t => t.state !== 'completed' && t.state !== 'cancelled')
          .map(t => ({ id: t.id, title: t.title, due: t.due_display, state: t.state })),
        candidates: (q.candidates ?? []).map(c => ({
          id: c.id,
          title: c.title,
          due: c.due_original,
          source: c.source_label,
        })),
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'notifications_list':
    case 'notifications_mark_all_read': {
      const [notifRes, remRes] = await Promise.all([
        request({ kind: 'get_notifications' }).catch(() => null),
        request({ kind: 'get_system_reminders', list: true }).catch(() => null),
      ]);
      const items = notifRes?.kind === 'notifications' ? notifRes.snapshot.items : [];
      const reminders = remRes?.kind === 'system_reminders' ? remRes.items : [];
      const remEnabled = remRes?.kind === 'system_reminders' ? remRes.status.enabled : false;
      const unreadNotifs = items.filter(n => !n.read);
      const unreadRems = reminders.filter(r => !r.read);
      if (intent.kind === 'notifications_mark_all_read') {
        for (const n of unreadNotifs) {
          await request({ kind: 'acknowledge_notification', id: n.id, dismiss: false }).catch(() => {});
        }
        for (const r of unreadRems) {
          await request({ kind: 'dismiss_system_reminder', token: r.token }).catch(() => {});
        }
        await host.onRefreshStatus();
        const card: AppControlCardData = {
          card: 'notifications',
          title: '未读通知已全部标为已读',
          unreadCount: 0,
          remindersEnabled: remEnabled,
          items: [],
          markedRead: true,
        };
        return { card, summary: cardSummaryText(card) };
      }
      const card: AppControlCardData = {
        card: 'notifications',
        title: '通知与系统提醒',
        unreadCount: unreadNotifs.length + unreadRems.length,
        remindersEnabled: remEnabled,
        items: reminders.slice(0, 8),
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'reminders_toggle': {
      const rem = await request({ kind: 'get_system_reminders', list: false });
      const curEnabled = rem.kind === 'system_reminders' ? rem.status.enabled : false;
      if (curEnabled === intent.enabled) {
        const card: AppControlCardData = {
          card: 'receipt',
          domain: 'profile',
          title: `到期与系统提醒已处于${intent.enabled ? '开启' : '关闭'}状态`,
          statusLabel: intent.enabled ? '已开启' : '已关闭',
          tone: 'ok',
          summary: `系统提醒当前已为${intent.enabled ? '开启' : '关闭'}状态。`,
        };
        return { card, summary: cardSummaryText(card) };
      }
      const card: AppControlCardData = {
        card: 'confirm_toggle',
        actionKind: intent.enabled ? 'reminders_enable' : 'reminders_disable',
        title: intent.enabled ? '开启到期与系统提醒' : '关闭到期与系统提醒',
        description: intent.enabled
          ? '开启后，任务临近截止或后台处理完成时将发送 Windows 系统提醒。'
          : '关闭后，织记不再弹出桌面系统通知，仍可在左下角通知中心查看记录。',
        currentState: `当前状态：${curEnabled ? '已开启' : '未开启'}`,
        confirmLabel: intent.enabled ? '确认开启提醒' : '确认关闭提醒',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'onboarding_replay': {
      host.onReplayOnboarding();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'profile',
        title: '已重新打开新手使用引导',
        statusLabel: '已打开',
        tone: 'ok',
        summary: '已为你重新启动织记使用引导流程。',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'memory_inspect': {
      const [mem, sem, audio, screen, imp] = await Promise.all([
        request({ kind: 'get_memory_settings' }).catch(() => null),
        request({ kind: 'get_semantic_status' }).catch(() => null),
        request({ kind: 'get_audio_capture_status' }).catch(() => null),
        request({ kind: 'get_screen_capture_status' }).catch(() => null),
        request({ kind: 'get_import_status' }).catch(() => null),
      ]);
      const memOn = mem?.kind === 'memory_settings' ? mem.settings.enabled : false;
      const rows: StatusRowItem[] = [
        { label: '本机工作记忆', value: memOn ? '已开启（本机加密存储）' : '未开启', tone: memOn ? 'ok' : 'warn', actionLabel: '管理', settingsTarget: 'memory' },
        { label: '离线语音识别与人声检测', value: audio?.kind === 'audio_capture_status' && audio.model_state === 'ready' ? '已就绪' : '待准备', tone: audio?.kind === 'audio_capture_status' && audio.model_state === 'ready' ? 'ok' : 'warn' },
        { label: '声纹说话人识别', value: imp?.kind === 'import_status' && imp.speech_state === 'ready' ? '已就绪' : '已内置按需加载', tone: 'ok' },
        { label: '文档与截图文字识别', value: screen?.kind === 'screen_capture_status' && screen.model_state === 'ready' ? '已就绪' : (imp?.kind === 'import_status' ? imp.image_text_state : '待准备'), tone: screen?.kind === 'screen_capture_status' && screen.model_state === 'ready' ? 'ok' : 'warn' },
        { label: '本机语义检索模型', value: sem?.kind === 'semantic_status' ? `${sem.model_state === 'ready' ? '已就绪' : sem.model_state}${sem.indexed ? ' · 已建索引' : ' · 尚未建索引'}` : '待核对', tone: sem?.kind === 'semantic_status' && sem.model_state === 'ready' ? 'ok' : 'warn' },
      ];
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'memory',
        title: '本机工作记忆与 5 项本地模型状态',
        statusLabel: memOn ? '记忆已开启' : '记忆未开启',
        tone: memOn ? 'ok' : 'warn',
        summary: '所有识别与语义索引模型均在你的电脑本地离线运行，不向第三方上传原始文件。',
        rows,
        ctaLabel: '前往记忆与资料设置',
        ctaSettingsTarget: 'memory',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'memory_toggle': {
      const mem = await request({ kind: 'get_memory_settings' });
      const curOn = mem.kind === 'memory_settings' ? mem.settings.enabled : false;
      if (curOn === intent.enabled) {
        const card: AppControlCardData = {
          card: 'receipt',
          domain: 'memory',
          title: `本机工作记忆已处于${intent.enabled ? '开启' : '关闭'}状态`,
          statusLabel: intent.enabled ? '已开启' : '已关闭',
          tone: 'ok',
          summary: `无需重复更改，本机工作记忆当前已${intent.enabled ? '开启' : '关闭'}。`,
        };
        return { card, summary: cardSummaryText(card) };
      }
      const card: AppControlCardData = {
        card: 'confirm_toggle',
        actionKind: intent.enabled ? 'memory_enable' : 'memory_disable',
        title: intent.enabled ? '开启本机工作记忆' : '关闭本机工作记忆',
        description: intent.enabled
          ? '开启后，织记将加密保存你的工作记录、导入资料与语音转录，并启用时间线、图谱与语义检索。'
          : '关闭后，新内容不再写入长期工作记忆，现有时间线与检索界面将暂停展示。',
        currentState: `当前状态：${curOn ? '已开启' : '未开启'}`,
        confirmLabel: intent.enabled ? '确认开启工作记忆' : '确认关闭工作记忆',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'semantic_rebuild': {
      const mem = await request({ kind: 'get_memory_settings' });
      if (mem.kind !== 'memory_settings' || !mem.settings.enabled) {
        const card: AppControlCardData = {
          card: 'confirm_toggle',
          actionKind: 'memory_enable',
          title: '重建语义索引需先开启工作记忆',
          description: '请先开启本机工作记忆，再重建本地语义检索索引。',
          currentState: '本机工作记忆：未开启',
          confirmLabel: '立即开启工作记忆',
        };
        return { card, summary: cardSummaryText(card) };
      }
      try {
        const res = await request({ kind: 'rebuild_semantic_index', expected_policy: mem.settings.policy_revision });
        await host.onRefreshStatus();
        const summary = res.kind === 'semantic_rebuilt'
          ? `语义索引重建完成：已索引 ${res.receipt.sources} 份来源、${res.receipt.documents} 篇文档、${res.receipt.vectors} 条语义向量（耗时 ${res.receipt.elapsed_ms}ms）。`
          : '已触发本地语义检索索引重建。';
        const card: AppControlCardData = {
          card: 'receipt',
          domain: 'memory',
          title: '本地语义检索索引已重建',
          statusLabel: '已完成',
          tone: 'ok',
          summary,
        };
        return { card, summary: cardSummaryText(card) };
      } catch (e) {
        const msg = (e as Error)?.message || '';
        const code = (e as { code?: string })?.code || '';
        if (code.includes('busy') || msg.includes('正在更新') || msg.includes('正在重建') || msg.includes('等待当前处理')) {
          const card: AppControlCardData = {
            card: 'receipt',
            domain: 'memory',
            title: '语义索引正在更新中',
            statusLabel: '后台处理中',
            tone: 'info',
            summary: msg || '语义索引正在后台更新，请等待当前处理结束后再试。',
            ctaLabel: '前往语义检索设置',
            ctaSettingsTarget: 'semantic',
          };
          return { card, summary: cardSummaryText(card) };
        }
        throw e;
      }
    }

    case 'retention_inspect': {
      const data = await request({ kind: 'get_data_settings', after: null });
      if (data.kind !== 'data_settings') throw Error('未能读取保留期限设置。');
      const s = data.settings;
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'memory',
        title: '音频与资料保留期限设置',
        statusLabel: `原音 ${s.audio_days} 天 · 文字 ${s.work_days} 天`,
        tone: 'info',
        summary: '可直接对我说「把音频原音保留期限改成7天」立即修改并持久化保存。',
        rows: [
          { label: '音频原音保留期限', value: `${s.audio_days} 天`, tone: 'ok' },
          { label: '业务文字与记录', value: `${s.work_days} 天`, tone: 'ok' },
          { label: '执行记录保留', value: `${s.execution_days} 天`, tone: 'neutral' },
          { label: '诊断记录保留', value: `${s.diagnostic_days} 天`, tone: 'neutral' },
        ],
        ctaLabel: '管理数据与保留期限',
        ctaSettingsTarget: 'memory',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'retention_set': {
      const res = await request({
        kind: 'set_retention_days',
        audio_days: intent.audioDays ?? null,
        work_days: intent.workDays ?? null,
        execution_days: intent.executionDays ?? null,
        diagnostic_days: intent.diagnosticDays ?? null,
      });
      await host.onRefreshStatus();
      if (res.kind !== 'data_settings') throw Error('未能核对保留期限更新回执。');
      const s = res.settings;
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'memory',
        title: '保留期限已更新并持久化保存',
        statusLabel: '已生效',
        tone: 'ok',
        summary: `最新保留策略：音频原音 ${s.audio_days} 天、业务文字与记录 ${s.work_days} 天、执行记录 ${s.execution_days} 天、诊断记录 ${s.diagnostic_days} 天。`,
        rows: [
          { label: '音频原音', value: `${s.audio_days} 天`, tone: 'ok' },
          { label: '业务文字与记录', value: `${s.work_days} 天`, tone: 'ok' },
          { label: '执行记录', value: `${s.execution_days} 天`, tone: 'neutral' },
          { label: '诊断记录', value: `${s.diagnostic_days} 天`, tone: 'neutral' },
        ],
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'import_open': {
      const mem = await request({ kind: 'get_memory_settings' }).catch(() => null);
      const memOn = mem?.kind === 'memory_settings' ? mem.settings.enabled : false;
      const card: AppControlCardData = {
        card: 'import_picker',
        title: '导入本地工作文档到记忆库',
        memoryEnabled: memOn,
      };
      return { card, summary: cardSummaryText(card) };
    }

    default:
      return executeAppControlExtra(intent, host);
  }
}
