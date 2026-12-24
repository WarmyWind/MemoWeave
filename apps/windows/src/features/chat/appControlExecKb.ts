import {
  kbApplySmartArchive,
  kbArchiveItems,
  kbCreateNode,
  kbCreateTimelineEntry,
  kbListGraph,
  kbMergeNodes,
  kbSmartCurateGraph,
  kbSmartCurateTimeline,
  kbSuggestSmartArchive,
  request,
} from '../../bridge';
import { cardSummaryText, type AppControlExecResult } from './appControlExec';
import type { AppControlCardData, AppControlHost, AppControlIntent } from './appControlTypes';

export type KbControlIntent = Extract<
  AppControlIntent,
  | { kind: 'memory_search' }
  | { kind: 'person_verify' }
  | { kind: 'kb_curate_graph' }
  | { kind: 'kb_curate_timeline' }
  | { kind: 'kb_smart_archive' }
  | { kind: 'kb_create_node' }
  | { kind: 'kb_create_timeline' }
  | { kind: 'kb_merge_nodes' }
>;

export async function executeKbControl(
  intent: KbControlIntent,
  host: AppControlHost,
): Promise<AppControlExecResult> {
  switch (intent.kind) {
    case 'memory_search': {
      const mem = await request({ kind: 'get_memory_settings' });
      if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
        const card: AppControlCardData = {
          card: 'confirm_toggle',
          actionKind: 'memory_enable',
          title: `搜索「${intent.query}」需先开启本机工作记忆`,
          description: '开启本机工作记忆后即可离线检索所有导入资料、语音转写与工作事件。',
          currentState: '本机工作记忆：未开启',
          confirmLabel: '立即开启工作记忆',
        };
        return { card, summary: cardSummaryText(card) };
      }
      const res = await request({ kind: 'quick_search', query: intent.query, limit: 8 });
      if (res.kind !== 'quick_search_results') throw Error('未能完成本地记忆检索。');
      const card: AppControlCardData = {
        card: 'memory_search',
        title: `本机记忆检索：「${intent.query}」`,
        query: intent.query,
        results: res.results,
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'person_verify': {
      const res = await request({ kind: 'list_people', event: null, after: null, query: intent.name });
      const items = res.kind === 'person_directory' ? res.items : [];
      const card: AppControlCardData = {
        card: 'person_verify',
        title: `人物核对：「${intent.name}」`,
        queryName: intent.name,
        matches: items.slice(0, 6).map(p => ({
          name: p.name,
          identity: p.identity,
          role: p.project_role,
          evidence: p.evidence,
          confirmed: Boolean(p.person),
        })),
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'kb_curate_graph': {
      const res = await kbSmartCurateGraph();
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'memory',
        title: '知识图谱智能梳理完成',
        statusLabel: `提炼 ${res.created_nodes.length} 节点`,
        tone: 'ok',
        summary: res.summary,
        rows: [
          { label: '新提炼核心节点', value: `${res.created_nodes.length} 个`, tone: 'ok' },
          { label: '新建关联边', value: `${res.created_edges} 条`, tone: 'ok' },
          { label: '关联孤岛实体', value: `${res.linked_islands} 项`, tone: 'ok' },
          { label: '待合并重复组', value: `${res.duplicate_groups.length} 组`, tone: res.duplicate_groups.length > 0 ? 'warn' : 'ok' },
        ],
        ctaLabel: '前往知识图谱查看',
        ctaNavigate: 'graph',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'kb_curate_timeline': {
      const res = await kbSmartCurateTimeline(null);
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'memory',
        title: '时间线智能梳理完成',
        statusLabel: '已生成摘要',
        tone: 'ok',
        summary: res.summary,
        rows: [
          { label: '摘要条目', value: res.digest_entry.title, tone: 'ok' },
          { label: '聚合原始记录', value: `${res.clustered_count} 条`, tone: 'ok' },
          { label: '提炼决策 / 待办', value: `${res.extracted_decisions} 项决策 · ${res.extracted_todos} 项待办`, tone: 'ok' },
        ],
        ctaLabel: '前往时间线查看',
        ctaNavigate: 'timeline',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'kb_smart_archive': {
      if (intent.targetName) {
        const snap = await kbListGraph({ query: intent.targetName, archive_mode: 'active' });
        const matched = snap.nodes.filter(n => n.label.toLowerCase().includes(intent.targetName!.toLowerCase()));
        if (matched.length > 0) {
          const res = await kbArchiveItems(
            matched.map(n => ({ target_kind: 'node' as const, target_id: n.id })),
            '对话智能归档',
            `按指令归档「${intent.targetName}」`,
          );
          await host.onRefreshStatus();
          const card: AppControlCardData = {
            card: 'receipt',
            domain: 'memory',
            title: `已归档「${intent.targetName}」`,
            statusLabel: `归档 ${res.affected} 项`,
            tone: 'ok',
            summary: `已将匹配节点（${matched.map(n => n.label).join('、')}）移入「已归档」，原有连边与依据完整保留。`,
            ctaLabel: '前往知识图谱',
            ctaNavigate: 'graph',
          };
          return { card, summary: cardSummaryText(card) };
        }
      }
      const suggestions = await kbSuggestSmartArchive();
      if (!suggestions.length) {
        const card: AppControlCardData = {
          card: 'receipt',
          domain: 'memory',
          title: '智能归档扫描完成',
          statusLabel: '无需归档',
          tone: 'info',
          summary: '当前活跃知识库未发现历史年度、已结项项目或已完成待归档条目。',
          ctaLabel: '前往知识图谱',
          ctaNavigate: 'graph',
        };
        return { card, summary: cardSummaryText(card) };
      }
      const res = await kbApplySmartArchive(
        suggestions.map(s => ({ target_kind: s.target_kind, target_id: s.target_id })),
        suggestions[0].archive_bucket,
        '对话触发智能归档',
      );
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'memory',
        title: `智能归档完成（${res.affected} 项）`,
        statusLabel: '已归档',
        tone: 'ok',
        summary: `已自动归档 ${res.affected} 项过往/已结项知识条目，随时可在图谱或时间线的「已归档」筛选中恢复。`,
        rows: suggestions.slice(0, 5).map(s => ({ label: s.title, value: s.archive_bucket, tone: 'neutral' as const })),
        ctaLabel: '前往知识图谱',
        ctaNavigate: 'graph',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'kb_create_node': {
      const node = await kbCreateNode({ kind: intent.nodeKind, title: intent.title });
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'memory',
        title: `已新建图谱节点「${node.label}」`,
        statusLabel: '已保存',
        tone: 'ok',
        summary: `节点「${node.label}」已写入本机 SQLite 知识库并同步至知识图谱。`,
        ctaLabel: '前往知识图谱查看',
        ctaNavigate: 'graph',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'kb_create_timeline': {
      const today = new Date().toLocaleDateString('sv-SE');
      const nowTime = intent.occurredTime || new Date().toTimeString().slice(0, 5);
      const entry = await kbCreateTimelineEntry({
        entry_type: 'note',
        title: intent.title,
        body: intent.title,
        occurred_date: today,
        occurred_time: nowTime,
        tags: ['对话补录'],
      });
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'memory',
        title: `已新增时间线记录「${entry.title}」`,
        statusLabel: `${entry.occurred_date} ${entry.occurred_time}`,
        tone: 'ok',
        summary: `该条工作记录已持久化写入 ${entry.occurred_date} 的时间线，可在时间线继续编辑或关联项目。`,
        ctaLabel: '前往时间线查看',
        ctaNavigate: 'timeline',
      };
      return { card, summary: cardSummaryText(card) };
    }

    case 'kb_merge_nodes': {
      const snap = await kbListGraph({ archive_mode: 'all' });
      const keep = snap.nodes.find(n => n.label.toLowerCase() === intent.targetName.toLowerCase())
        ?? snap.nodes.find(n => n.label.toLowerCase().includes(intent.targetName.toLowerCase()));
      const sources = snap.nodes.filter(n => n.id !== keep?.id && n.label.toLowerCase().includes(intent.sourceName.toLowerCase()));
      if (!keep || !sources.length) {
        const card: AppControlCardData = {
          card: 'receipt',
          domain: 'memory',
          title: '未找到可合并的匹配节点',
          statusLabel: '请核对名称',
          tone: 'warn',
          summary: `未能同时定位「${intent.sourceName}」与「${intent.targetName}」，请前往知识图谱的「智能梳理」一键检测重复组。`,
          ctaLabel: '前往知识图谱',
          ctaNavigate: 'graph',
        };
        return { card, summary: cardSummaryText(card) };
      }
      const res = await kbMergeNodes(keep.id, sources.map(s => s.id));
      await host.onRefreshStatus();
      const card: AppControlCardData = {
        card: 'receipt',
        domain: 'memory',
        title: `已合并入「${res.kept_node.label}」`,
        statusLabel: `合并 ${res.merged_ids.length} 项`,
        tone: 'ok',
        summary: `已将 ${sources.map(s => `「${s.label}」`).join('、')} 合并至「${res.kept_node.label}」，并完整保留全部别名、${res.rewired_edges} 条关系与来源依据。`,
        ctaLabel: '前往知识图谱查看',
        ctaNavigate: 'graph',
      };
      return { card, summary: cardSummaryText(card) };
    }
  }
}
