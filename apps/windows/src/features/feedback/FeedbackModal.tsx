import { CheckCircle2, Copy, ExternalLink, MessageSquarePlus, Send, ShieldCheck, SlidersHorizontal, X } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { toast } from 'sonner';
import { UiSwitch } from '../../components/ui/Switch';
import { openSafeExternalUrl } from '../settings/PiOAuthCard';
import {
  buildFeedbackMarkdown,
  buildGitHubIssueUrl,
  buildSanitizedDesktopDiagnostics,
  FEEDBACK_CATEGORIES,
  isValidFeedbackEndpoint,
  readFeedbackEndpoint,
  saveFeedbackEndpoint,
  submitFeedbackToEndpoint,
  type DesktopDiagnosticsInput,
  type FeedbackCategory,
} from './feedbackHelpers';

export function FeedbackModal({
  open,
  onClose,
  diagnosticsInput,
}: {
  open: boolean;
  onClose: () => void;
  diagnosticsInput: DesktopDiagnosticsInput;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [category, setCategory] = useState<FeedbackCategory>('ux');
  const [title, setTitle] = useState('');
  const [description, setDescription] = useState('');
  const [contact, setContact] = useState('');
  const [includeDiagnostics, setIncludeDiagnostics] = useState(true);
  const [endpointUrl, setEndpointUrl] = useState(() => readFeedbackEndpoint());
  const [submitting, setSubmitting] = useState(false);
  const [submittedUrl, setSubmittedUrl] = useState<string | null>(null);
  const [error, setError] = useState('');

  useEffect(() => {
    const dlg = dialogRef.current;
    if (!dlg) return;
    if (open) {
      if (!dlg.open) dlg.showModal();
      setError('');
      setSubmittedUrl(null);
    } else if (dlg.open) {
      dlg.close();
    }
    return () => {
      if (dlg.open) dlg.close();
    };
  }, [open]);

  const diagnosticsText = useMemo(
    () =>
      buildSanitizedDesktopDiagnostics({
        ...diagnosticsInput,
        viewportWidth: typeof window !== 'undefined' ? window.innerWidth : undefined,
        viewportHeight: typeof window !== 'undefined' ? window.innerHeight : undefined,
      }),
    [diagnosticsInput, open],
  );

  const selectedCat = FEEDBACK_CATEGORIES.find(c => c.id === category) ?? FEEDBACK_CATEGORIES[0];
  const hasDirectEndpoint = isValidFeedbackEndpoint(endpointUrl);
  const canSubmit = title.trim().length >= 2 && description.trim().length >= 4 && !submitting;

  const draft = {
    category,
    title,
    description,
    contact,
    includeDiagnostics,
    diagnosticsText,
  };

  async function handleDirectSubmit() {
    if (!canSubmit || !hasDirectEndpoint) return;
    setSubmitting(true);
    setError('');
    try {
      const res = await submitFeedbackToEndpoint(
        endpointUrl,
        draft,
        diagnosticsInput.appVersion || 'unknown',
      );
      if (!res.ok) {
        setError(res.error || '提交失败，可改用 GitHub Issues 或复制内容提交。');
        return;
      }
      setSubmittedUrl(res.issueUrl || '');
      toast.success(res.issueNumber ? `反馈已提交（Issue #${res.issueNumber}）` : '感谢你的反馈，已成功提交');
      setTitle('');
      setDescription('');
    } catch (e) {
      setError((e as Error).message || '网络请求失败，可改用 GitHub Issues 或复制内容提交。');
    } finally {
      setSubmitting(false);
    }
  }

  async function handleOpenGitHubIssue() {
    if (!canSubmit) {
      setError('请先填写简短标题（至少 2 字）和反馈内容（至少 4 字）。');
      return;
    }
    setError('');
    const url = buildGitHubIssueUrl(draft);
    await openSafeExternalUrl(url);
    toast.success('已打开预填好的 GitHub Issue 页面');
  }

  async function handleCopyMarkdown() {
    const md = `# ${selectedCat.issueTag} ${title.trim() || '用户体验反馈'}\n\n${buildFeedbackMarkdown(draft)}`;
    try {
      await navigator.clipboard.writeText(md);
      toast.success('已复制脱敏反馈内容到剪贴板');
    } catch {
      setError('无法访问剪贴板，请手动选中复制。');
    }
  }

  function handleSaveEndpoint(next: string) {
    setEndpointUrl(next);
    if (!next.trim() || isValidFeedbackEndpoint(next)) {
      saveFeedbackEndpoint(next);
    }
  }

  if (!open) return null;

  return (
    <dialog
      ref={dialogRef}
      className="feedback-dialog"
      aria-modal="true"
      aria-labelledby="feedback-modal-title"
      data-testid="feedback-modal"
      onCancel={e => {
        e.preventDefault();
        onClose();
      }}
      onClick={e => {
        if (e.target === dialogRef.current) onClose();
      }}
    >
      <div className="feedback-dialog-head">
        <div className="feedback-dialog-title-wrap">
          <span className="feedback-dialog-icon" aria-hidden="true">
            <MessageSquarePlus size={16} strokeWidth={1.85} />
          </span>
          <div>
            <h2 id="feedback-modal-title">用户体验反馈</h2>
            <p>你的每一条建议都会直达织记迭代清单 · 支持 GitHub Issues 与免登录直交双通道</p>
          </div>
        </div>
        <button type="button" className="btn-ghost feedback-close-btn" aria-label="关闭反馈弹窗" onClick={onClose}>
          <X size={16} aria-hidden="true" />
        </button>
      </div>

      <div className="feedback-dialog-body">
        <div className="feedback-cat-row" role="radiogroup" aria-label="反馈类型">
          {FEEDBACK_CATEGORIES.map(opt => (
            <button
              key={opt.id}
              type="button"
              role="radio"
              aria-checked={category === opt.id}
              className={`feedback-cat-pill${category === opt.id ? ' is-active' : ''}`}
              onClick={() => setCategory(opt.id)}
            >
              {opt.label}
            </button>
          ))}
        </div>

        <label className="feedback-field">
          <span>标题</span>
          <input
            type="text"
            maxLength={100}
            placeholder="一句话概括问题或建议，例如：图谱双击展开动画希望再快一点"
            value={title}
            onChange={e => { setTitle(e.target.value); setError(''); }}
          />
        </label>

        <label className="feedback-field">
          <span>详细描述</span>
          <textarea
            rows={4}
            maxLength={3500}
            placeholder={selectedCat.placeholder}
            value={description}
            onChange={e => { setDescription(e.target.value); setError(''); }}
          />
        </label>

        <label className="feedback-field">
          <span>联系称呼或邮箱（可选）</span>
          <input
            type="text"
            maxLength={100}
            placeholder="留空则完全匿名；如需进展回访可留称呼或邮箱"
            value={contact}
            onChange={e => setContact(e.target.value)}
          />
        </label>

        <div className="feedback-privacy-box">
          <div className="feedback-privacy-row">
            <div className="feedback-privacy-copy">
              <strong>
                <ShieldCheck size={13} aria-hidden="true" />
                附带脱敏运行环境信息
              </strong>
              <small>仅包含版本号、主题与窗口尺寸；绝不含记忆数据、录音、聊天记录或本机路径。</small>
            </div>
            <UiSwitch
              checked={includeDiagnostics}
              ariaLabel="附带脱敏运行环境信息"
              onCheckedChange={setIncludeDiagnostics}
            />
          </div>
          {includeDiagnostics && (
            <pre className="feedback-diag-preview" data-testid="feedback-diag-preview">{diagnosticsText}</pre>
          )}
        </div>

        <details className="settings-disclosure feedback-relay-disclosure">
          <summary>
            <SlidersHorizontal size={12} aria-hidden="true" />
            <span>免登录直交接口（可选 Cloudflare Worker 中转 URL）</span>
          </summary>
          <div className="feedback-relay-body">
            <input
              type="url"
              aria-label="免登录反馈中转接口 URL"
              placeholder="https://memoweave-feedback-relay.your-name.workers.dev"
              value={endpointUrl}
              onChange={e => handleSaveEndpoint(e.target.value)}
            />
            <small>部署仓库内 <code>tools/feedback-worker/</code> 免费 Worker 后填入即可开启应用内免登录直交。</small>
          </div>
        </details>

        {submittedUrl !== null && (
          <div className="bkp-banner is-ok" role="status">
            <div className="bkp-banner-head">
              <CheckCircle2 size={14} aria-hidden="true" />
              <strong>反馈已成功提交，感谢支持织记变得更好！</strong>
            </div>
            {submittedUrl && (
              <button type="button" className="btn-ghost" onClick={() => void openSafeExternalUrl(submittedUrl)}>
                <ExternalLink size={12} aria-hidden="true" />
                <span>查看已创建的 Issue</span>
              </button>
            )}
          </div>
        )}

        {error && <p className="feedback-inline-warn" role="alert">{error}</p>}
      </div>

      <div className="feedback-dialog-foot">
        <button type="button" className="btn-ghost" onClick={() => void handleCopyMarkdown()}>
          <Copy size={13} aria-hidden="true" />
          <span>复制脱敏内容</span>
        </button>
        <div className="feedback-dialog-foot-right">
          {hasDirectEndpoint ? (
            <>
              <button type="button" className="btn-secondary" disabled={!canSubmit} onClick={() => void handleOpenGitHubIssue()}>
                <ExternalLink size={13} aria-hidden="true" />
                <span>GitHub Issues</span>
              </button>
              <button type="button" className="btn-primary" disabled={!canSubmit} onClick={() => void handleDirectSubmit()}>
                <Send size={13} aria-hidden="true" />
                <span>{submitting ? '正在提交…' : '免登录直接提交'}</span>
              </button>
            </>
          ) : (
            <button type="button" className="btn-primary" disabled={!canSubmit} onClick={() => void handleOpenGitHubIssue()}>
              <ExternalLink size={13} aria-hidden="true" />
              <span>通过 GitHub Issues 提交</span>
            </button>
          )}
        </div>
      </div>
    </dialog>
  );
}
