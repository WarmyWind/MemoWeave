import { useState, type FormEvent } from 'react';
import { toast } from 'sonner';
import { updateAudioTranscriptUnit, type AudioTranscriptUnitUpdatedResult } from '../../bridge';
import {
  formatTranscriptEditToast,
  TRANSCRIPT_UNIT_MAX_CHARS,
  validateTranscriptUnitEdit,
} from './sourceMediaHelpers';

export function TranscriptEditInline({
  sourceKey,
  unitIndex,
  initialText,
  onCancel,
  onSaved,
}: {
  sourceKey: string;
  unitIndex: number;
  initialText: string;
  onCancel: () => void;
  onSaved: (result: AudioTranscriptUnitUpdatedResult) => Promise<void> | void;
}) {
  const [draft, setDraft] = useState(initialText);
  const [saving, setSaving] = useState(false);
  const [err, setErr] = useState('');

  const check = validateTranscriptUnitEdit(draft, initialText);

  async function submitEdit() {
    if (saving) return;
    const validated = validateTranscriptUnitEdit(draft, initialText);
    if (!validated.ok) {
      setErr(validated.error);
      return;
    }
    if (validated.unchanged) {
      onCancel();
      return;
    }
    setSaving(true);
    setErr('');
    try {
      const res = await updateAudioTranscriptUnit(sourceKey, unitIndex, validated.trimmed);
      toast.success(formatTranscriptEditToast(res.suggestions_added));
      await onSaved(res);
    } catch (e) {
      const msg = (e as Error).message || '保存转写修改失败，请稍后重试。';
      setErr(msg);
      toast.error(msg);
    } finally {
      setSaving(false);
    }
  }

  function handleSubmit(e: FormEvent) {
    e.preventDefault();
    void submitEdit();
  }

  return (
    <form
      className="unit-edit-form"
      onSubmit={handleSubmit}
      onKeyDown={e => {
        if (e.key === 'Escape') {
          e.stopPropagation();
          onCancel();
        } else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
          e.preventDefault();
          void submitEdit();
        }
      }}
    >
      <textarea
        className="unit-edit-textarea"
        rows={3}
        autoFocus
        disabled={saving}
        aria-label="编辑转写文字"
        placeholder="输入修改后的转写内容"
        value={draft}
        onChange={e => { setDraft(e.target.value); if (err) setErr(''); }}
      />
      {err && <p className="speaker-claim-err" role="alert">{err}</p>}
      <div className="unit-edit-footer">
        <span className="unit-edit-count" data-over={check.chars > TRANSCRIPT_UNIT_MAX_CHARS || undefined}>
          {check.chars} / {TRANSCRIPT_UNIT_MAX_CHARS}
        </span>
        <div className="speaker-claim-actions">
          <button
            type="submit"
            className="btn-primary speaker-claim-submit"
            disabled={saving || !check.ok}
          >
            {saving ? '保存中…' : '保存修改'}
          </button>
          <button
            type="button"
            className="btn-ghost speaker-claim-cancel"
            disabled={saving}
            onClick={onCancel}
          >
            取消
          </button>
        </div>
      </div>
    </form>
  );
}
