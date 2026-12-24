import { FlaskConical, RotateCw, Smartphone, Wand2 } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  acceptHotwordSuggestion,
  dismissHotwordSuggestion,
  listHotwordSuggestions,
  previewHotwordCorrection,
  reapplyHotwordsRecent,
  type HotwordCorrectionPreview,
  type HotwordSuggestion,
  type HotwordsReappliedResult,
  type PerceptionPolicy,
} from '../../bridge';
import { UiSelect } from '../../components/ui/Select';
import { UiSwitch } from '../../components/ui/Switch';
import { subscribeStateChange } from '../../lib/useEventSync';
import { HotwordChipsEditor } from './HotwordChipsEditor';
import { HotwordSuggestionsCard } from './HotwordSuggestionsCard';

const REAPPLY_DAY_OPTIONS = [
  { value: '7', label: '7 天' },
  { value: '14', label: '14 天' },
  { value: '30', label: '30 天' },
  { value: '90', label: '90 天' },
];

const REASON_LABELS: Record<string, string> = {
  alias: '显式映射',
  exact_pinyin: '同音',
  fuzzy_pinyin: '模糊音',
  ascii_case: '大小写',
};

export function HotwordSettingsSection({
  draft,
  connected,
  memoryReady,
  refreshRevision,
  disabled,
  onPatch,
  onPolicySynced,
}: {
  draft: PerceptionPolicy;
  connected: boolean;
  memoryReady: boolean;
  refreshRevision: number;
  disabled: boolean;
  onPatch: (patch: Partial<PerceptionPolicy>) => void;
  onPolicySynced?: (policy: PerceptionPolicy) => void;
}) {
  const [kbCount, setKbCount] = useState<number | null>(null);
  const [sample, setSample] = useState('');
  const [testing, setTesting] = useState(false);
  const [preview, setPreview] = useState<HotwordCorrectionPreview | null>(null);
  const [testError, setTestError] = useState('');
  const [suggestions, setSuggestions] = useState<HotwordSuggestion[]>([]);
  const [busyIds, setBusyIds] = useState<Record<string, boolean>>({});
  const [reapplyDays, setReapplyDays] = useState('7');
  const [reapplying, setReapplying] = useState(false);
  const [reapplyResult, setReapplyResult] = useState<HotwordsReappliedResult | null>(null);
  const [reapplyError, setReapplyError] = useState('');
  const alive = useRef(true);

  const loadSuggestions = useCallback(async () => {
    if (!connected) return;
    try {
      const list = await listHotwordSuggestions();
      if (alive.current) setSuggestions(list.filter(s => s.status === 'pending'));
    } catch {
      // non-fatal
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    if (!connected) {
      setSuggestions([]);
      return () => { alive.current = false; };
    }
    void loadSuggestions();
    const unsub = subscribeStateChange(['data', 'control'], () => void loadSuggestions());
    return () => { alive.current = false; unsub(); };
  }, [connected, refreshRevision, loadSuggestions]);

  useEffect(() => {
    if (!connected || !memoryReady || !draft.hotword_use_kb_names) {
      setKbCount(0);
      return;
    }
    let active = true;
    void previewHotwordCorrection({ text: '', hotword_use_kb_names: true })
      .then(res => {
        if (active) setKbCount(res.kb_term_count);
      })
      .catch(() => {
        if (active) setKbCount(null);
      });
    return () => { active = false; };
  }, [connected, memoryReady, draft.hotword_use_kb_names, refreshRevision]);

  async function runPreview() {
    const text = sample.trim();
    if (!connected || !text || testing) return;
    setTesting(true);
    setTestError('');
    try {
      const res = await previewHotwordCorrection({
        text,
        hotwords: draft.hotwords,
        hotword_use_kb_names: draft.hotword_use_kb_names,
        hotword_fuzzy_pinyin: draft.hotword_fuzzy_pinyin,
      });
      setPreview(res);
      setKbCount(res.kb_term_count);
    } catch (e) {
      setTestError((e as Error).message || '试测失败，请稍后重试。');
    } finally {
      setTesting(false);
    }
  }

  async function handleAcceptSuggestion(item: HotwordSuggestion) {
    if (!connected || busyIds[item.id]) return;
    setBusyIds(prev => ({ ...prev, [item.id]: true }));
    try {
      const res = await acceptHotwordSuggestion(item.id);
      if (!alive.current) return;
      setSuggestions(prev => prev.filter(s => s.id !== item.id));
      if (onPolicySynced) {
        onPolicySynced(res.policy);
      } else {
        onPatch({
          hotwords: res.policy.hotwords,
          hotwords_revision: res.policy.hotwords_revision,
          hotwords_updated_at_ms: res.policy.hotwords_updated_at_ms,
        });
      }
      toast.success(`已加入热词库：${res.suggestion.entry}`);
      void loadSuggestions();
    } catch (e) {
      if (alive.current) toast.error((e as Error).message || '加入热词库失败。');
    } finally {
      if (alive.current) setBusyIds(prev => { const n = { ...prev }; delete n[item.id]; return n; });
    }
  }

  async function handleDismissSuggestion(item: HotwordSuggestion) {
    if (!connected || busyIds[item.id]) return;
    setBusyIds(prev => ({ ...prev, [item.id]: true }));
    try {
      await dismissHotwordSuggestion(item.id);
      if (!alive.current) return;
      setSuggestions(prev => prev.filter(s => s.id !== item.id));
      toast('已忽略该热词推荐');
      void loadSuggestions();
    } catch (e) {
      if (alive.current) toast.error((e as Error).message || '忽略热词推荐失败。');
    } finally {
      if (alive.current) setBusyIds(prev => { const n = { ...prev }; delete n[item.id]; return n; });
    }
  }

  async function handleReapplyHotwords() {
    if (!connected || disabled || reapplying) return;
    setReapplying(true);
    setReapplyError('');
    try {
      const days = Number(reapplyDays) || 7;
      const res = await reapplyHotwordsRecent(days);
      if (!alive.current) return;
      setReapplyResult(res);
      toast.success(res.summary || `已扫描 ${res.scanned_sources} 条录音，更新 ${res.updated_sources} 条（共纠偏 ${res.total_replacements} 处）`);
    } catch (e) {
      if (alive.current) {
        const msg = (e as Error).message || '批量重应用热词失败，请稍后重试。';
        setReapplyError(msg);
        toast.error(msg);
      }
    } finally {
      if (alive.current) setReapplying(false);
    }
  }

  const subDisabled = disabled || !draft.hotword_correction_enabled;

  return (
    <div className="setting-row-block pcp-row-stack">
      <div className="pcp-hotword-toggle-row">
        <div>
          <strong className="pcp-card-title">
            <Wand2 size={14} aria-hidden="true" />
            启用热词同音纠偏
            <span className="settings-pill pcp-hw-sync-pill" title="已配对手机与桌面端自动双向同步热词库">
              <Smartphone size={11} aria-hidden="true" />
              手机双向同步 · v{draft.hotwords_revision ?? 0}
            </span>
          </strong>
          <small>
            语音识别后自动按显式映射、英文大小写与保守同音规则纠偏，原始 ASR 文本完整保留在元数据中。
          </small>
        </div>
        <UiSwitch
          checked={draft.hotword_correction_enabled}
          disabled={disabled}
          ariaLabel="启用热词同音纠偏"
          onCheckedChange={v => onPatch({ hotword_correction_enabled: v })}
        />
      </div>

      <HotwordSuggestionsCard
        suggestions={suggestions}
        busyIds={busyIds}
        disabled={!connected || disabled}
        onAccept={item => void handleAcceptSuggestion(item)}
        onDismiss={item => void handleDismissSuggestion(item)}
      />

      <HotwordChipsEditor
        hotwords={draft.hotwords}
        disabled={disabled}
        onChange={hotwords => onPatch({ hotwords })}
      />

      <div className="pcp-hw-reapply">
        <div className="pcp-hw-reapply-bar">
          <div className="pcp-hw-reapply-label">
            <span>对近</span>
            <UiSelect
              value={reapplyDays}
              options={REAPPLY_DAY_OPTIONS}
              ariaLabel="热词重应用天数范围"
              disabled={!connected || disabled || reapplying}
              className="pcp-hw-reapply-select"
              onValueChange={setReapplyDays}
            />
            <span>录音重新应用热词纠偏</span>
          </div>
          <button
            type="button"
            className="btn-secondary pcp-hw-reapply-btn"
            disabled={!connected || disabled || reapplying}
            onClick={() => void handleReapplyHotwords()}
          >
            <RotateCw size={12.5} className={reapplying ? 'spin' : undefined} aria-hidden="true" />
            {reapplying ? '正在重跑…' : '立即重跑'}
          </button>
        </div>
        {reapplyError && <p className="pcp-picker-err">{reapplyError}</p>}
        {reapplyResult && !reapplyError && (
          <p className="pcp-hw-reapply-summary" role="status">{reapplyResult.summary}</p>
        )}
      </div>

      <div className="pcp-hotword-sub">
        <div className={`pcp-hotword-toggle-row${subDisabled ? ' is-dim' : ''}`}>
          <span className="pcp-hotword-toggle-label">模糊音匹配（z/zh、in/ing、n/l）</span>
          <UiSwitch
            checked={draft.hotword_fuzzy_pinyin}
            disabled={subDisabled}
            ariaLabel="模糊音匹配"
            onCheckedChange={v => onPatch({ hotword_fuzzy_pinyin: v })}
          />
        </div>
        <div className={`pcp-hotword-toggle-row${subDisabled ? ' is-dim' : ''}`}>
          <span className="pcp-hotword-toggle-label">
            自动引入知识库已确认人名与项目名
            {draft.hotword_use_kb_names && kbCount !== null && (
              <span className="settings-pill">已加载 {kbCount} 个知识库词条</span>
            )}
          </span>
          <UiSwitch
            checked={draft.hotword_use_kb_names}
            disabled={subDisabled}
            ariaLabel="自动引入知识库已确认人名与项目名"
            onCheckedChange={v => onPatch({ hotword_use_kb_names: v })}
          />
        </div>
      </div>

      <div className="pcp-hotword-preview">
        <div className="pcp-hotword-preview-row">
          <input
            type="text"
            className="pcp-full-input"
            aria-label="纠偏试测输入"
            placeholder="输入转写句试测，如：请林芝威确认PU4的灯他计划"
            disabled={!connected || testing}
            value={sample}
            onChange={e => { setSample(e.target.value); setTestError(''); }}
            onKeyDown={e => { if (e.key === 'Enter') { e.preventDefault(); void runPreview(); } }}
          />
          <button
            type="button"
            className="btn-secondary pcp-add-btn"
            disabled={!connected || testing || !sample.trim()}
            onClick={() => void runPreview()}
          >
            <FlaskConical size={13} aria-hidden="true" />
            {testing ? '试测中…' : '纠偏试测'}
          </button>
        </div>
        {testError && <p className="pcp-picker-err">{testError}</p>}
        {preview && !testError && (
          preview.changed ? (
            <div className="pcp-hotword-preview-out">
              <div><strong>纠偏结果：</strong>{preview.text}</div>
              <div className="pcp-hotword-chips">
                {preview.replacements.map((r, i) => (
                  <span
                    key={`${r.start_char}-${r.end_char}-${i}`}
                    className="pcp-hotword-chip"
                    title={REASON_LABELS[r.reason] ?? r.reason}
                  >
                    {r.from} → {r.to}
                  </span>
                ))}
              </div>
            </div>
          ) : (
            <div className="pcp-hotword-preview-out is-unchanged">未触发替换（原文已匹配）</div>
          )
        )}
      </div>
    </div>
  );
}
