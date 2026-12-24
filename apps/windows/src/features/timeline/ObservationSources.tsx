import {useCallback, useEffect, useRef, useState} from 'react';
import {request, type EventDetail} from '../../bridge';
import {SourceDrawer, sourceTimeText} from '../evidence/SourceDrawer';
import {resolveActiveSourceAfterRefresh, selectionFromSource, stableSourceKey, type ActiveSourceSelection} from '../evidence/sourceSelectionHelpers';
import {SpeakerReview} from '../events/SpeakerReview';

export function ObservationSources({episode, refreshRevision, onReviewSaved}: {episode: string; refreshRevision: number; onReviewSaved?: () => void}) {
  const [open, setOpen] = useState(false);
  const [detail, setDetail] = useState<EventDetail | null>(null);
  const [selection, setSelection] = useState<ActiveSourceSelection | null>(null);
  const [review, setReview] = useState<{key: string; label: string} | null>(null);
  const [notice, setNotice] = useState('');
  const [error, setError] = useState('');
  const generation = useRef(0);
  const reading = useRef(false);
  const trigger = useRef<HTMLButtonElement | null>(null);

  const read = useCallback(async (force = false) => {
    if (reading.current && !force) return;
    reading.current = true;
    const token = ++generation.current;
    try {
      const view = await request({kind: 'read_observation_sources', episode});
      if (token !== generation.current) return;
      if (view.kind !== 'event_detail' || view.detail.id !== episode) throw new Error('当前采集来源暂不可读。');
      const fresh = view.detail;
      setDetail(fresh);
      setSelection(current => {
        if (!current) return null;
        const matched = resolveActiveSourceAfterRefresh(fresh.sources, current.id, current.sourceKey, current.revision);
        return matched ? selectionFromSource(matched) : null;
      });
      setReview(current => current && fresh.sources.some(source => source.units.some(unit => unit.speaker_review_key === current.key)) ? current : null);
      setError('');
    } catch (cause) {
      if (token === generation.current) {
        setDetail(null);
        setSelection(null);
        setReview(null);
        setError(cause instanceof Error ? cause.message : '当前采集来源暂不可读。');
      }
    } finally {
      if (token === generation.current) reading.current = false;
    }
  }, [episode]);

  useEffect(() => {
    if (!open) return;
    void read(true);
    const timer = setInterval(() => {if (!document.hidden) void read();}, 2000);
    return () => {generation.current++; reading.current = false; clearInterval(timer);};
  }, [open, read, refreshRevision]);

  const closeSource = useCallback(() => {setSelection(null); trigger.current?.focus();}, []);
  const source = detail && selection ? resolveActiveSourceAfterRefresh(detail.sources, selection.id, selection.sourceKey, selection.revision) : null;

  return <div className="observation-sources">
    <button className="evidence-action" aria-expanded={open} onClick={() => {
      if (open) {setSelection(null); setReview(null); setDetail(null); setError('');}
      setOpen(!open);
    }}>{open ? '收起采集来源' : '查看采集来源'}</button>
    {notice && <p className="feedback-notice" role="status">{notice}</p>}
    {open && <>
      {error && <p className="detail-error" role="alert">{error}</p>}
      {!error && !detail && <p role="status">正在核验来源……</p>}
      {detail && <div className="source-links">{detail.sources.map(item => <button key={item.id} aria-expanded={source?.id === item.id}
          onClick={event => {trigger.current = event.currentTarget; setSelection(selectionFromSource(item));}}>{item.label}
          <span>{sourceTimeText(item.original_time)} · {item.units.length} 个片段</span></button>)}</div>}
      {detail && detail.sources.length === 0 && <p className="muted">当前没有可读取的来源。</p>}
    </>}
    {source && detail && <SourceDrawer key={stableSourceKey(source)} source={source} onClose={closeSource} reviewOpen={!!review}
      voiceContext={{context:'observation',recordId:episode,version:detail.version}}
      onReviewSpeaker={(key, label) => setReview({key, label})}
      onSpeakerClaimed={async () => { onReviewSaved?.(); await read(true); }} />}
    {detail && review && <SpeakerReview context="observation" recordId={episode} version={detail.version}
      segmentKey={review.key} label={review.label} voiceAvailable={!!source?.media_handle} onClose={() => setReview(null)} onApplied={needsReview => {
        setNotice(needsReview ? '发言人已确认，相关记录与任务仍需复核。' : '发言人已确认。');
        setReview(null);
        onReviewSaved?.();
        void read(true);
      }} />}
  </div>;
}
