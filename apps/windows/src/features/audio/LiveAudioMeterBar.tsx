import { useEffect, useMemo, useRef, useState } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { Star } from 'lucide-react';
import { toast } from 'sonner';
import {
  addVoiceBookmark,
  getAudioLiveLevel,
  type AudioLiveLevel,
  type VoiceBookmarkCategory,
} from '../../bridge';
import {
  computeWaveformBarHeights,
  formatDbValue,
  resolveAudioMeterStatus,
  VOICE_BOOKMARK_CATEGORIES,
} from './audioHelpers';
import './audio-perception.css';

export interface LiveAudioMeterBarProps {
  active: boolean;
  compact?: boolean;
  initialLevel?: AudioLiveLevel | null;
}

export function LiveAudioMeterBar({
  active,
  compact = false,
  initialLevel = null,
}: LiveAudioMeterBarProps) {
  const [level, setLevel] = useState<AudioLiveLevel | null>(initialLevel);
  const [phase, setPhase] = useState(0);
  const aliveRef = useRef(true);

  useEffect(() => {
    if (initialLevel) setLevel(initialLevel);
  }, [initialLevel]);

  useEffect(() => {
    aliveRef.current = true;
    if (!active) {
      if (!initialLevel) setLevel(null);
      return () => {
        aliveRef.current = false;
      };
    }

    if (!initialLevel) {
      void getAudioLiveLevel()
        .then(next => {
          if (aliveRef.current) {
            setLevel(next);
            setPhase(p => p + 1);
          }
        })
        .catch(() => {});
    }

    let unlisten: (() => void) | null = null;
    if (isTauri()) {
      void listen<AudioLiveLevel>('memoweave-audio-level', event => {
        if (!aliveRef.current || !event.payload) return;
        setLevel(event.payload);
        setPhase(p => (p + 1) % 10000);
      })
        .then(fn => {
          if (aliveRef.current) unlisten = fn;
          else fn();
        })
        .catch(() => {});
    }

    return () => {
      aliveRef.current = false;
      unlisten?.();
    };
  }, [active, initialLevel]);

  const status = useMemo(() => resolveAudioMeterStatus(level, active), [level, active]);
  const bars = useMemo(() => computeWaveformBarHeights(level, active, phase), [level, active, phase]);

  return (
    <div
      className={`live-audio-meter${compact ? ' is-compact' : ''}`}
      data-testid="live-audio-meter-bar"
      data-tone={status.tone}
      role="status"
      aria-label={`实时音频电平：${status.label}`}
    >
      <div className="live-audio-meter-top">
        <span className="live-audio-status-pill" data-tone={status.tone}>
          <span className="live-audio-status-dot" aria-hidden="true" />
          <span>{status.label}</span>
        </span>
        <span className="live-audio-db-readout">
          {level?.active
            ? `当前 ${formatDbValue(level.db_fs)} · 底噪 ${formatDbValue(level.noise_floor_db)}`
            : '等待音频输入'}
        </span>
      </div>

      <div className="audio-meter-bars" aria-hidden="true">
        {bars.map((pct, index) => (
          <span
            key={index}
            className="audio-meter-bar"
            data-tone={status.tone}
            style={{ height: `${pct}%` }}
          />
        ))}
      </div>
    </div>
  );
}

export interface QuickVoiceBookmarkBarProps {
  compact?: boolean;
  disabled?: boolean;
  sourceId?: string;
  timelineEntryId?: string;
  onBookmarked?: () => void;
}

export function QuickVoiceBookmarkBar({
  compact = false,
  disabled = false,
  sourceId,
  timelineEntryId,
  onBookmarked,
}: QuickVoiceBookmarkBarProps) {
  const [selectedCategory, setSelectedCategory] = useState<VoiceBookmarkCategory>('highlight');
  const [busy, setBusy] = useState(false);

  async function submitBookmark(category: VoiceBookmarkCategory) {
    if (busy || disabled) return;
    setBusy(true);
    try {
      const catInfo = VOICE_BOOKMARK_CATEGORIES.find(c => c.id === category);
      await addVoiceBookmark({
        source_id: sourceId,
        timeline_entry_id: timelineEntryId,
        category,
        label: catInfo ? `${catInfo.label}标记` : '重点标记',
      });
      toast.success(`已标记重点（${catInfo?.label ?? '重点'}）`);
      onBookmarked?.();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : '标记重点失败');
    } finally {
      setBusy(false);
    }
  }

  return (
    <div
      className={`quick-voice-bookmark-bar${compact ? ' is-compact' : ''}`}
      data-testid="quick-voice-bookmark-bar"
    >
      <button
        type="button"
        className="quick-voice-bookmark-trigger"
        data-testid="quick-voice-bookmark-btn"
        disabled={disabled || busy}
        onClick={() => void submitBookmark(selectedCategory)}
      >
        <Star size={12.5} strokeWidth={2} aria-hidden="true" />
        <span>{busy ? '标记中…' : '标记重点'}</span>
      </button>
      <div className="quick-voice-bookmark-chips" role="group" aria-label="重点标记分类">
        {VOICE_BOOKMARK_CATEGORIES.map(cat => (
          <button
            key={cat.id}
            type="button"
            className={`quick-voice-cat-chip${selectedCategory === cat.id ? ' is-selected' : ''}`}
            aria-pressed={selectedCategory === cat.id}
            disabled={disabled || busy}
            onClick={() => {
              setSelectedCategory(cat.id);
              void submitBookmark(cat.id);
            }}
          >
            {cat.label}
          </button>
        ))}
      </div>
    </div>
  );
}
