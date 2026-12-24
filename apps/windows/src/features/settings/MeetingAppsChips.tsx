import { Plus, X } from 'lucide-react';
import { useState } from 'react';
import { formatMeetingAppChip, normalizeMeetingAppInput } from './meetingDualTrackHelpers';

export function MeetingAppsChips({
  apps,
  disabled,
  onAdd,
  onRemove,
}: {
  apps: string[];
  disabled: boolean;
  onAdd: (exe: string) => void;
  onRemove: (exe: string) => void;
}) {
  const [draft, setDraft] = useState('');
  const [err, setErr] = useState('');

  function submit() {
    if (disabled) return;
    const norm = normalizeMeetingAppInput(draft);
    if (!norm) {
      setErr('请输入有效进程名（如 webex.exe 或 slack.exe）');
      return;
    }
    if (apps.some(a => a.toLowerCase() === norm)) {
      setErr(`${norm} 已在会议应用列表中`);
      return;
    }
    if (apps.length >= 32) {
      setErr('最多支持配置 32 个会议应用进程');
      return;
    }
    setErr('');
    setDraft('');
    onAdd(norm);
  }

  return (
    <div className="mdt-apps-wrap">
      <div className="mdt-apps-head">
        <span className="mdt-apps-label">触发双轨的会议应用（{apps.length}/32）</span>
      </div>
      <div className="mdt-chips" role="list" aria-label="已配置的会议应用">
        {apps.map(exe => {
          const chip = formatMeetingAppChip(exe);
          return (
            <span key={chip.exe} className="mdt-chip" role="listitem" title={chip.exe}>
              <span>{chip.label}</span>
              <button
                type="button"
                className="mdt-chip-remove"
                disabled={disabled}
                aria-label={`移除 ${chip.label}`}
                title={`移除 ${chip.label}`}
                onClick={() => onRemove(chip.exe)}
              >
                <X size={11} strokeWidth={2.2} aria-hidden="true" />
              </button>
            </span>
          );
        })}
        {apps.length === 0 && <span className="mdt-empty">尚未添加会议进程，可在下方添加 .exe 名称</span>}
      </div>
      <div className="mdt-add-row">
        <input
          type="text"
          className="mdt-add-input"
          aria-label="添加自定义会议应用进程"
          placeholder="输入自定义会议进程（如 webex.exe）"
          disabled={disabled || apps.length >= 32}
          value={draft}
          onChange={e => { setDraft(e.target.value); setErr(''); }}
          onKeyDown={e => { if (e.key === 'Enter') { e.preventDefault(); submit(); } }}
        />
        <button
          type="button"
          className="btn-secondary mdt-add-btn"
          disabled={disabled || !draft.trim() || apps.length >= 32}
          onClick={submit}
        >
          <Plus size={13} aria-hidden="true" />
          添加
        </button>
      </div>
      {err && <p className="pcp-picker-err">{err}</p>}
    </div>
  );
}
