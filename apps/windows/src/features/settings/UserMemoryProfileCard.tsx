import { Brain, Plus, Save, X } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  getUserMemoryProfile,
  saveUserMemoryProfile,
  type UserMemoryProfile,
} from '../../bridge';
import { UiSwitch } from '../../components/ui/Switch';
import { subscribeStateChange } from '../../lib/useEventSync';
import {
  addProfileChips,
  formatGlossaryLines,
  parseGlossaryLines,
  PROFILE_MAX_GLOSSARY,
  PROFILE_MAX_PREFS,
  PROFILE_MAX_PROJECTS,
  PROFILE_MAX_ROLE,
  PROFILE_MAX_STYLE,
  removeProfileChip,
  validateUserMemoryProfileDraft,
} from './r38ProfileBriefingHelpers';
import './backup.css';
import './r38-personal.css';

type ProfileForm = Omit<UserMemoryProfile, 'updated_at_ms'>;

const EMPTY_PROFILE: ProfileForm = {
  enabled: false,
  display_role: '',
  reporting_style: '',
  focus_projects: [],
  domain_glossary: [],
  custom_preferences: '',
};

export function UserMemoryProfileCard({
  connected,
  refreshRevision = 0,
}: {
  connected: boolean;
  refreshRevision?: number;
}) {
  const [form, setForm] = useState<ProfileForm>(EMPTY_PROFILE);
  const [glossaryText, setGlossaryText] = useState('');
  const [projectInput, setProjectInput] = useState('');
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState('');
  const alive = useRef(true);
  const dirtyRef = useRef(false);
  const saveLockRef = useRef(false);
  dirtyRef.current = dirty;

  const load = useCallback(async (force = false) => {
    if (!connected) return;
    setLoading(true);
    try {
      const p = await getUserMemoryProfile();
      if (!alive.current) return;
      if (force || !dirtyRef.current) {
        setForm({
          enabled: p.enabled,
          display_role: p.display_role,
          reporting_style: p.reporting_style,
          focus_projects: p.focus_projects ?? [],
          domain_glossary: p.domain_glossary ?? [],
          custom_preferences: p.custom_preferences,
        });
        setGlossaryText(formatGlossaryLines(p.domain_glossary ?? []));
        setDirty(false);
      }
      setError('');
    } catch {
      // non-fatal
    } finally {
      if (alive.current) setLoading(false);
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    if (!connected) return () => { alive.current = false; };
    void load(true);
    const unsub = subscribeStateChange(['data'], () => {
      if (!saveLockRef.current && !dirtyRef.current) void load(false);
    });
    return () => { alive.current = false; unsub(); };
  }, [connected, refreshRevision, load]);

  function patch(next: Partial<ProfileForm>) {
    setForm(prev => ({ ...prev, ...next }));
    setDirty(true);
    setError('');
  }

  function commitProjectInput() {
    const raw = projectInput.trim();
    if (!raw) return;
    patch({ focus_projects: addProfileChips(form.focus_projects, raw, PROFILE_MAX_PROJECTS) });
    setProjectInput('');
  }

  async function handleSave() {
    if (!connected || saving || saveLockRef.current) return;
    const projects = projectInput.trim()
      ? addProfileChips(form.focus_projects, projectInput, PROFILE_MAX_PROJECTS)
      : form.focus_projects;
    const glossary = parseGlossaryLines(glossaryText, PROFILE_MAX_GLOSSARY);
    const payload: ProfileForm = {
      enabled: form.enabled,
      display_role: form.display_role.trim(),
      reporting_style: form.reporting_style.trim(),
      focus_projects: projects,
      domain_glossary: glossary,
      custom_preferences: form.custom_preferences.trim(),
    };
    const err = validateUserMemoryProfileDraft(payload);
    if (err) { setError(err); return; }
    saveLockRef.current = true;
    setSaving(true);
    setError('');
    try {
      const saved = await saveUserMemoryProfile(payload);
      if (!alive.current) return;
      setForm({
        enabled: saved.enabled,
        display_role: saved.display_role,
        reporting_style: saved.reporting_style,
        focus_projects: saved.focus_projects ?? [],
        domain_glossary: saved.domain_glossary ?? [],
        custom_preferences: saved.custom_preferences,
      });
      setGlossaryText(formatGlossaryLines(saved.domain_glossary ?? []));
      setProjectInput('');
      setDirty(false);
      toast.success('长期工作画像已保存');
    } catch (e) {
      if (alive.current) {
        const msg = (e as Error).message || '保存长期工作画像失败。';
        setError(msg);
        toast.error(msg);
      }
    } finally {
      saveLockRef.current = false;
      if (alive.current) setSaving(false);
    }
  }

  const disabled = !connected || saving || loading;
  const glossaryCount = parseGlossaryLines(glossaryText, PROFILE_MAX_GLOSSARY).length;

  return (
    <section className="memory-settings ergo-section" aria-labelledby="user-memory-profile-title">
      <div className="settings-card-head">
        <div>
          <h2 id="user-memory-profile-title" className="bkp-section-heading">
            <Brain size={15} aria-hidden="true" />
            长期工作画像与偏好记忆
          </h2>
          <p>跨会话沉淀角色职责、当前重点项目与团队术语，让 AI 在每次对话中直接贴合你的工作语境。</p>
        </div>
        <span className="settings-pill" data-tone={form.enabled ? 'positive' : undefined} role="status">
          {form.enabled ? '自动注入已开启' : '未启用'}
        </span>
      </div>

      <div className="bkp-card">
        <div className="bkp-toggle-row">
          <div>
            <strong>跨会话自动注入工作画像</strong>
            <small>开启后在每次新对话自动注入精简工作画像（≤ 1,200 字），仅保存在本机数据库</small>
          </div>
          <UiSwitch
            checked={form.enabled}
            disabled={disabled}
            ariaLabel="跨会话自动注入工作画像"
            onCheckedChange={v => patch({ enabled: v })}
          />
        </div>

        <div className="bkp-two-col">
          <label className="bkp-field">
            <span>角色与职责</span>
            <input
              type="text"
              maxLength={PROFILE_MAX_ROLE}
              placeholder="例如：后端架构负责人 / 产品经理"
              disabled={disabled}
              value={form.display_role}
              onChange={e => patch({ display_role: e.target.value })}
            />
          </label>
          <label className="bkp-field">
            <span>偏好回复风格</span>
            <input
              type="text"
              maxLength={PROFILE_MAX_STYLE}
              placeholder="例如：结论先行、附风险与行动建议"
              disabled={disabled}
              value={form.reporting_style}
              onChange={e => patch({ reporting_style: e.target.value })}
            />
          </label>
        </div>
        <div className="bkp-field">
          <div className="r38-field-head">
            <span>当前重点项目</span>
            <span className="r38-field-count">{form.focus_projects.length} / {PROFILE_MAX_PROJECTS}</span>
          </div>
          <div className="bkp-input-row">
            <input
              type="text"
              aria-label="添加当前重点项目"
              placeholder="输入项目名后回车或点击添加（支持逗号分隔批量添加）"
              disabled={disabled || form.focus_projects.length >= PROFILE_MAX_PROJECTS}
              value={projectInput}
              onChange={e => { setProjectInput(e.target.value); setDirty(true); setError(''); }}
              onKeyDown={e => {
                if (e.key === 'Enter') { e.preventDefault(); commitProjectInput(); }
              }}
            />
            <button
              type="button"
              className="btn-secondary bkp-action-btn"
              disabled={disabled || !projectInput.trim()}
              onClick={commitProjectInput}
            >
              <Plus size={13} aria-hidden="true" />添加
            </button>
          </div>
          {form.focus_projects.length > 0 && (
            <div className="r38-chips-wrap" aria-label="当前重点项目标签">
              {form.focus_projects.map(item => (
                <span key={item} className="r38-chip">
                  <span>{item}</span>
                  <button
                    type="button"
                    className="r38-chip-remove"
                    aria-label={`移除项目 ${item}`}
                    disabled={disabled}
                    onClick={() => patch({ focus_projects: removeProfileChip(form.focus_projects, item) })}
                  >
                    <X size={11} aria-hidden="true" />
                  </button>
                </span>
              ))}
            </div>
          )}
        </div>

        <label className="bkp-field">
          <div className="r38-field-head">
            <span>常用缩写与领域术语</span>
            <span className="r38-field-count">{glossaryCount} / {PROFILE_MAX_GLOSSARY}</span>
          </div>
          <textarea
            className="r38-profile-textarea"
            rows={3}
            placeholder={'每行一条，例如：\nLH-2026 = 灯塔计划\nPU4 = 第四代推理引擎'}
            disabled={disabled}
            value={glossaryText}
            onChange={e => { setGlossaryText(e.target.value); setDirty(true); setError(''); }}
          />
        </label>

        <label className="bkp-field">
          <span>其他长期偏好</span>
          <textarea
            className="r38-profile-textarea"
            rows={2}
            maxLength={PROFILE_MAX_PREFS}
            placeholder="例如：汇报默认按「进展 / 风险 / 下周计划」三段输出，金额单位统一为万元"
            disabled={disabled}
            value={form.custom_preferences}
            onChange={e => patch({ custom_preferences: e.target.value })}
          />
        </label>

        {error && <p className="bkp-inline-err" role="alert">{error}</p>}

        <div className="ergo-actions">
          <small className="bkp-muted-line">
            {dirty ? '有未保存的画像更改' : '修改并保存后，下一次对话即时生效'}
          </small>
          <button
            type="button"
            className="btn-primary bkp-action-btn"
            disabled={!connected || saving}
            onClick={() => void handleSave()}
          >
            <Save size={13} aria-hidden="true" />
            <span>{saving ? '保存中…' : '保存工作画像'}</span>
          </button>
        </div>
      </div>
    </section>
  );
}
