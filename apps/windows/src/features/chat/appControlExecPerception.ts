import {
  clearPerceptionSnooze,
  getPerceptionPolicy,
  getPerceptionStatus,
  getWindowWatchPresets,
  savePerceptionPolicy,
  snoozePerceptionToday,
  type WindowWatchPreset,
  type WindowWatchRule,
} from '../../bridge';
import { channelNextTransitionMs, formatDaysSummary, formatHm, makeLocalId, presetMatchesRule, stateLabel } from '../settings/perceptionHelpers';
import { cardSummaryText, type AppControlExecResult } from './appControlExec';
import type { AppControlCardData, AppControlHost, AppControlIntent, StatusRowItem } from './appControlTypes';

type PerceptionIntent = Extract<
  AppControlIntent,
  | { kind: 'perception_schedule_set' }
  | { kind: 'perception_schedule_disable' }
  | { kind: 'perception_snooze_today' }
  | { kind: 'perception_snooze_clear' }
  | { kind: 'perception_watchlist_add' }
  | { kind: 'perception_watchlist_toggle' }
  | { kind: 'perception_hotwords_add' }
  | { kind: 'perception_hotwords_toggle' }
  | { kind: 'perception_meeting_dual_track_toggle' }
  | { kind: 'perception_status_inspect' }
>;

const PRESET_ALIASES: Record<string, string[]> = {
  word: ['word', '文档', 'winword'],
  powerpoint: ['ppt', 'pptx', 'powerpoint', '演示', '幻灯片', 'powerpnt'],
  excel: ['excel', '表格', 'xls', 'xlsx'],
  wps_writer: ['wps文字', 'wps 文字', 'wps文档'],
  wps_presentation: ['wps演示', 'wps 演示', 'wps ppt', 'wpp'],
  wps_spreadsheet: ['wps表格', 'wps 表格', 'et'],
  notepad: ['记事本', 'notepad'],
  vscode: ['vscode', 'vs code', 'code'],
  edge: ['edge', 'msedge'],
  chrome: ['chrome', '谷歌浏览器'],
  feishu: ['飞书', 'feishu', 'lark'],
  dingtalk: ['钉钉', 'dingtalk'],
  wxwork: ['企业微信', '企微', 'wxwork'],
  notion: ['notion'],
  obsidian: ['obsidian'],
};

function matchPresetsForQuery(query: string, presets: WindowWatchPreset[]): WindowWatchPreset[] {
  const q = query.trim().toLowerCase();
  if (!q) return [];
  if (q === 'wps' || q === 'wps office') {
    return presets.filter(p => p.id.startsWith('wps_'));
  }
  const hits = presets.filter(p => {
    if (p.label.toLowerCase() === q || p.id.toLowerCase() === q) return true;
    const aliases = PRESET_ALIASES[p.id] ?? [];
    return aliases.some(a => a === q || (a.length >= 3 && q.includes(a)));
  });
  return hits;
}

export async function executePerceptionControl(
  intent: PerceptionIntent,
  host: AppControlHost,
): Promise<AppControlExecResult> {
  switch (intent.kind) {
    case 'perception_schedule_set': {
      const cur = await getPerceptionPolicy();
      const scopeLabel = intent.scope === 'audio' ? '仅音频' : intent.scope === 'screen' ? '仅窗口' : '音频 + 窗口';
      const sameIdx = cur.schedules.findIndex(
        s => s.label === intent.label && s.days_of_week.join(',') === intent.daysOfWeek.join(','),
      );
      const nextRule = {
        id: sameIdx >= 0 ? cur.schedules[sameIdx].id : makeLocalId('sched'),
        label: intent.label,
        enabled: true,
        days_of_week: intent.daysOfWeek,
        start_hm: intent.startHm,
        end_hm: intent.endHm,
        scope: intent.scope,
      };
      const schedules = sameIdx >= 0
        ? cur.schedules.map((s, i) => (i === sameIdx ? nextRule : s))
        : [...cur.schedules, nextRule];
      await savePerceptionPolicy({ ...cur, schedule_enabled: true, schedules }, cur.revision);
      await host.onRefreshStatus();
      const overnight = intent.endHm <= intent.startHm ? '（跨午夜）' : '';
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: `已设置主动感知时段：${intent.label} ${intent.startHm}–${intent.endHm}${overnight}`,
        statusLabel: '已生效',
        tone: 'ok',
        summary: `已启用「按时间段主动感知」，${formatDaysSummary(intent.daysOfWeek)} ${intent.startHm}–${intent.endHm}${overnight}（${scopeLabel}）将自动运行。`,
        rows: [
          { label: '适用日期', value: formatDaysSummary(intent.daysOfWeek), tone: 'ok' },
          { label: '时间范围', value: `${intent.startHm}–${intent.endHm}${overnight}`, tone: 'ok' },
          { label: '作用域', value: scopeLabel, tone: 'neutral' },
        ],
        ctaLabel: '管理感知策略',
        ctaSettingsTarget: 'perception',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'perception_schedule_disable': {
      const cur = await getPerceptionPolicy();
      await savePerceptionPolicy({ ...cur, schedule_enabled: false }, cur.revision);
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: '已关闭主动感知时间段限制',
        statusLabel: '已关闭',
        tone: 'ok',
        summary: '已关闭按时间段自动休眠，主动感知不再受时间表限制（原有规则已保留，可随时重新开启）。',
        ctaLabel: '管理感知策略',
        ctaSettingsTarget: 'perception',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'perception_snooze_today': {
      const updated = await snoozePerceptionToday();
      await host.onRefreshStatus();
      const until = formatHm(updated.snooze_until_ms) || '00:00';
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: '今天的主动感知已暂停至明天',
        statusLabel: '今日已暂停',
        tone: 'warn',
        summary: `已暂停今日的音频与窗口主动感知，将于次日 ${until} 自动恢复。需要提前恢复时说「恢复主动感知」即可。`,
        ctaLabel: '查看感知策略',
        ctaSettingsTarget: 'perception',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'perception_snooze_clear': {
      await clearPerceptionSnooze();
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: '已恢复主动感知',
        statusLabel: '已恢复',
        tone: 'ok',
        summary: '已取消今日暂停，主动感知将按当前时间段与窗口白名单规则正常运行。',
        ctaLabel: '查看感知策略',
        ctaSettingsTarget: 'perception',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'perception_watchlist_toggle': {
      const cur = await getPerceptionPolicy();
      await savePerceptionPolicy({ ...cur, watchlist_enabled: intent.enabled }, cur.revision);
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: intent.enabled ? '已开启窗口白名单自动感知' : '已关闭窗口白名单自动感知',
        statusLabel: intent.enabled ? '已开启' : '已关闭',
        tone: 'ok',
        summary: intent.enabled
          ? `切换到已配置的 ${cur.watchlist.filter(r => r.enabled).length} 条白名单应用窗口时将自动开启感知。`
          : '已停用窗口白名单自动感知（规则已保留）。',
        ctaLabel: '管理窗口白名单',
        ctaSettingsTarget: 'perception',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'perception_watchlist_add': {
      const [cur, presets] = await Promise.all([getPerceptionPolicy(), getWindowWatchPresets()]);
      let watchlist: WindowWatchRule[] = [...cur.watchlist];
      const addedLabels: string[] = [];
      for (const raw of intent.appQueries) {
        const hits = matchPresetsForQuery(raw, presets);
        if (hits.length > 0) {
          for (const preset of hits) {
            const existing = watchlist.find(r => presetMatchesRule(preset, r));
            if (existing) {
              watchlist = watchlist.map(r => (r.id === existing.id ? { ...r, enabled: true } : r));
              addedLabels.push(existing.label);
            } else {
              const baseId = `preset-${preset.id}`;
              const id = watchlist.some(r => r.id === baseId) ? makeLocalId(baseId) : baseId;
              watchlist.push({
                id,
                label: preset.label,
                enabled: true,
                process_names: [...preset.process_names],
                title_include: [],
                title_exclude: [],
                capture_text: preset.capture_text,
                capture_images: preset.capture_images,
                auto_project_id: null,
              });
              addedLabels.push(preset.label);
            }
          }
        } else {
          const clean = raw.trim();
          if (!clean) continue;
          const isExe = /\.exe$/i.test(clean);
          watchlist.push({
            id: makeLocalId('watch'),
            label: clean,
            enabled: true,
            process_names: isExe ? [clean] : [],
            title_include: isExe ? [] : [clean],
            title_exclude: [],
            capture_text: true,
            capture_images: true,
            auto_project_id: null,
          });
          addedLabels.push(clean);
        }
      }
      const uniqueLabels = Array.from(new Set(addedLabels));
      await savePerceptionPolicy({ ...cur, watchlist_enabled: true, watchlist }, cur.revision);
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: `已配置窗口自动感知：${uniqueLabels.join('、')}`,
        statusLabel: '已生效',
        tone: 'ok',
        summary: `已启用窗口白名单并添加/启用 ${uniqueLabels.length} 项规则（${uniqueLabels.join('、')}）。切换到这些应用窗口时将自动开始感知，内置敏感窗口屏蔽始终生效。`,
        ctaLabel: '编辑窗口白名单',
        ctaSettingsTarget: 'perception',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'perception_hotwords_add': {
      const cur = await getPerceptionPolicy();
      const merged = [...cur.hotwords];
      const added: string[] = [];
      for (const raw of intent.entries) {
        const entry = raw.trim();
        if (!entry) continue;
        const aliasSep = entry.includes('=>') ? '=>' : entry.includes('->') ? '->' : null;
        if (aliasSep) {
          const wrongKey = entry.split(aliasSep)[0].trim().toLowerCase();
          const idx = merged.findIndex(m => {
            const sep = m.includes('=>') ? '=>' : m.includes('->') ? '->' : null;
            return sep !== null && m.split(sep)[0].trim().toLowerCase() === wrongKey;
          });
          if (idx >= 0) merged[idx] = entry;
          else merged.push(entry);
          added.push(entry);
        } else if (!merged.some(m => m.trim().toLowerCase() === entry.toLowerCase())) {
          merged.push(entry);
          added.push(entry);
        }
      }
      const saved = await savePerceptionPolicy({ ...cur, hotwords: merged }, cur.revision);
      await host.onRefreshStatus();
      const label = added.length ? added.join('、') : intent.entries.join('、');
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: added.length ? `已添加语音热词：${label}` : '热词已存在，无需重复添加',
        statusLabel: `共 ${saved.hotwords.length} 条`,
        tone: 'ok',
        summary: added.length
          ? `已保存 ${added.length} 条热词/纠偏规则（${label}）。当前热词同音纠偏${saved.hotword_correction_enabled ? '已开启' : '未开启'}。`
          : `「${label}」已在热词列表中。`,
        ctaLabel: '管理热词与试测',
        ctaSettingsTarget: 'perception',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'perception_hotwords_toggle': {
      const cur = await getPerceptionPolicy();
      await savePerceptionPolicy({ ...cur, hotword_correction_enabled: intent.enabled }, cur.revision);
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: intent.enabled ? '已开启热词同音纠偏' : '已关闭热词同音纠偏',
        statusLabel: intent.enabled ? '已开启' : '已关闭',
        tone: 'ok',
        summary: intent.enabled
          ? `已启用语音识别后热词纠偏（当前已配置 ${cur.hotwords.length} 条自定义词条，原始 ASR 文本仍完整保留）。`
          : '已停用热词同音纠偏，后续语音识别将直接保留原始转写文本（词条列表已保留）。',
        ctaLabel: '管理热词设置',
        ctaSettingsTarget: 'perception',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'perception_meeting_dual_track_toggle': {
      const cur = await getPerceptionPolicy();
      await savePerceptionPolicy({ ...cur, auto_meeting_dual_track: intent.enabled }, cur.revision);
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: intent.enabled ? '已开启会议双轨自动收音' : '已关闭会议双轨自动收音',
        statusLabel: intent.enabled ? '已开启' : '已关闭',
        tone: 'ok',
        summary: intent.enabled
          ? '检测到腾讯会议、飞书、Teams、Zoom 等会议应用时，将自动并行采集我方麦克风与远端回环音轨（无外放时自动降级为单轨）。'
          : '已关闭会议双轨自动感知（已配置的会议应用列表已保留）。',
        ctaLabel: '管理音频与会议设置',
        ctaSettingsTarget: 'microphone',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'perception_status_inspect': {
      const [policy, st] = await Promise.all([getPerceptionPolicy(), getPerceptionStatus()]);
      const enabledScheds = policy.schedules.filter(s => s.enabled);
      const enabledWatch = policy.watchlist.filter(w => w.enabled);
      const schedSummary = !policy.schedule_enabled
        ? `未启用时间段限制（已存 ${policy.schedules.length} 条）`
        : enabledScheds.length
          ? enabledScheds.map(s => `${s.label} ${s.start_hm}–${s.end_hm}`).join('；')
          : '已启用但暂无时段规则';
      const watchSummary = !policy.watchlist_enabled
        ? `未启用（已存 ${policy.watchlist.length} 条）`
        : policy.watchlist_mode === 'all_except_denied'
          ? '除屏蔽外全部窗口'
          : enabledWatch.length
            ? enabledWatch.map(w => w.label).join('、')
            : '已启用但白名单为空';
      const audioNext = channelNextTransitionMs(st, 'audio');
      const screenNext = channelNextTransitionMs(st, 'screen');
      const rows: StatusRowItem[] = [
        { label: '音频感知状态', value: stateLabel('audio', st.audio_state, audioNext), tone: st.audio_state === 'active' ? 'ok' : st.audio_state === 'snoozed' ? 'warn' : 'neutral' },
        { label: '窗口感知状态', value: stateLabel('screen', st.screen_state, screenNext), tone: st.screen_state === 'active' ? 'ok' : st.screen_state === 'snoozed' ? 'warn' : 'neutral' },
        { label: '时间段规则', value: schedSummary, tone: policy.schedule_enabled ? 'ok' : 'neutral' },
        { label: '窗口白名单', value: watchSummary, tone: policy.watchlist_enabled ? 'ok' : 'neutral' },
        { label: '多模态识图', value: st.vision_ready ? (policy.image_vision_enabled ? '就绪 · 已启用' : '就绪 · 已关闭') : '未就绪（纯文本 OCR）', tone: st.vision_ready && policy.image_vision_enabled ? 'ok' : 'neutral' },
        {
          label: '会议双轨收音',
          value: st.meeting_dual_track?.active
            ? (st.meeting_dual_track.local_track_active && st.meeting_dual_track.remote_track_active
              ? `双轨采集中 · ${st.meeting_dual_track.meeting_app || '会议应用'}`
              : `单轨降级 · ${st.meeting_dual_track.meeting_app || '会议应用'}`)
            : (policy.auto_meeting_dual_track ?? true)
              ? '待机 · 等待会议窗口触发'
              : '已关闭',
          tone: st.meeting_dual_track?.active
            ? (st.meeting_dual_track.local_track_active && st.meeting_dual_track.remote_track_active ? 'ok' : 'warn')
            : 'neutral',
        },
        { label: '热词同音纠偏', value: policy.hotword_correction_enabled ? `已启用（${policy.hotwords.length} 条词条）` : `已关闭（${policy.hotwords.length} 条词条）`, tone: policy.hotword_correction_enabled ? 'ok' : 'neutral' },
        { label: '自动归档', value: policy.auto_archive_enabled ? `超过 ${policy.auto_archive_after_days} 天自动归档` : '未启用', tone: policy.auto_archive_enabled ? 'ok' : 'neutral' },
      ];
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'capture',
        title: '主动感知规则与运行状态',
        statusLabel: st.audio_state === 'snoozed' || st.screen_state === 'snoozed' ? '今日已暂停' : '已读取',
        tone: st.audio_state === 'snoozed' || st.screen_state === 'snoozed' ? 'warn' : 'info',
        summary: `音频：${stateLabel('audio', st.audio_state, audioNext)}；窗口：${stateLabel('screen', st.screen_state, screenNext)}。`,
        rows,
        ctaLabel: '前往感知策略设置',
        ctaSettingsTarget: 'perception',
      };
      return { card, summary: cardSummaryText(card) };
    }
  }
}
