import { useEffect, useRef, useState } from 'react';

type GraphemeSegmenter = {
  segment(input: string): Iterable<{ segment: string }>;
};

let cachedSegmenter: GraphemeSegmenter | null | undefined;

function getGraphemeSegmenter(): GraphemeSegmenter | null {
  if (cachedSegmenter !== undefined) return cachedSegmenter;
  try {
    const IntlWithSegmenter = Intl as unknown as {
      Segmenter?: new (
        locales?: string | string[],
        options?: { granularity: 'grapheme' | 'word' | 'sentence' },
      ) => GraphemeSegmenter;
    };
    cachedSegmenter = IntlWithSegmenter.Segmenter
      ? new IntlWithSegmenter.Segmenter(undefined, { granularity: 'grapheme' })
      : null;
  } catch {
    cachedSegmenter = null;
  }
  return cachedSegmenter;
}

function isSafePlainChar(code: number): boolean {
  return (
    (code >= 0x20 && code <= 0x7e) ||
    (code >= 0x4e00 && code <= 0x9fff) ||
    (code >= 0x3000 && code <= 0x303f) ||
    (code >= 0xff00 && code <= 0xffef)
  );
}

function mayMergeAtGraphemeBoundary(tail: string, suffix: string): boolean {
  if (!tail || !suffix) return false;
  const tailEnd = tail.charCodeAt(tail.length - 1);
  const suffixStart = suffix.charCodeAt(0);
  if (isSafePlainChar(tailEnd) && isSafePlainChar(suffixStart)) {
    return false;
  }
  return true;
}

/**
 * Splits text into Unicode grapheme clusters (falling back to codepoints) so
 * CJK characters, surrogate pairs, ZWJ emoji sequences, and combining marks
 * never tear mid-character during progressive frame-paced reveal.
 */
export function splitGraphemes(text: string): string[] {
  if (!text) return [];
  const segmenter = getGraphemeSegmenter();
  if (segmenter) {
    const clusters: string[] = [];
    for (const part of segmenter.segment(text)) {
      clusters.push(part.segment);
    }
    return clusters;
  }
  return Array.from(text);
}

/**
 * Computes an adaptive per-frame grapheme drain budget at 60fps for genuine
 * silky ChatGPT/Claude-style typewriter cadence (~90–270 chars/s, never dumping
 * giant walls of text in a single frame):
 * - remaining <= 12: 1–2 graphemes/frame (~60–120 chars/s, smooth readable tail)
 * - remaining <= 80: 2–3 graphemes/frame (~120–180 chars/s)
 * - remaining <= 300: 3–5 graphemes/frame (~180–300 chars/s)
 * - remaining > 300: up to 10 graphemes/frame (1,500-char replies finish in ~3.3s)
 */
export function computeRevealStep(remaining: number, elapsedMs = 16.67): number {
  if (remaining <= 0) return 0;
  let baseStep: number;
  if (remaining <= 12) {
    baseStep = remaining <= 4 ? 1 : 2;
  } else if (remaining <= 80) {
    baseStep = Math.min(3, Math.max(2, Math.ceil(remaining / 30)));
  } else if (remaining <= 300) {
    baseStep = Math.min(5, Math.max(3, Math.ceil(remaining / 48)));
  } else {
    baseStep = Math.min(10, Math.max(5, Math.ceil(remaining / 55)));
  }
  const frameFactor = Math.max(0.5, Math.min(3, elapsedMs / 16.67));
  return Math.min(remaining, Math.max(1, Math.round(baseStep * frameFactor)));
}

export interface SmoothRevealFrame {
  text: string;
  done: boolean;
  revealing: boolean;
  shownCount: number;
  totalCount: number;
}

/**
 * Pure frame-paced reveal state machine (DOM-free and directly testable).
 *
 * When `animateReveal === true` (live turns), flipping `active` from `true` → `false`
 * OR delivering an entire reply in one chunk does NOT abruptly snap — it smoothly
 * finishes draining remaining graphemes at 60fps until complete (still snapping
 * immediately if `hidden === true` so background tabs waste zero CPU).
 * When `animateReveal === false` (restored history), text renders 100% instantly.
 */
export class SmoothStreamRevealer {
  private targetText = '';
  private graphemes: string[] = [];
  private shownCount = 0;
  private active = false;
  private animateReveal = false;

  constructor(initialText = '', active = false, animateReveal = active) {
    this.update(initialText, active, false, animateReveal);
  }

  private get shouldAnimate(): boolean {
    return this.active || this.animateReveal;
  }

  private renderCurrent(): string {
    if (this.shownCount <= 0) return '';
    if (this.shownCount >= this.graphemes.length) return this.targetText;
    return this.graphemes.slice(0, this.shownCount).join('');
  }

  get state(): SmoothRevealFrame {
    const totalCount = this.graphemes.length;
    const done = this.shownCount >= totalCount;
    return {
      text: this.renderCurrent(),
      done,
      revealing: this.shouldAnimate && !done,
      shownCount: this.shownCount,
      totalCount,
    };
  }

  snap(): SmoothRevealFrame {
    this.shownCount = this.graphemes.length;
    return this.state;
  }

  update(
    nextText: string,
    active: boolean,
    hidden = false,
    animateReveal: boolean = active,
  ): SmoothRevealFrame {
    const prevText = this.targetText;
    this.active = active;
    this.animateReveal = animateReveal;

    if (nextText !== prevText) {
      if (prevText.length > 0 && nextText.startsWith(prevText)) {
        const suffix = nextText.slice(prevText.length);
        if (
          this.graphemes.length > 0 &&
          mayMergeAtGraphemeBoundary(this.graphemes[this.graphemes.length - 1], suffix)
        ) {
          let tail = this.graphemes.pop()!;
          while (
            this.graphemes.length > 0 &&
            this.graphemes[this.graphemes.length - 1].endsWith('\u200D')
          ) {
            tail = this.graphemes.pop()! + tail;
          }
          const merged = splitGraphemes(tail + suffix);
          for (const g of merged) {
            this.graphemes.push(g);
          }
        } else {
          const added = splitGraphemes(suffix);
          for (const g of added) {
            this.graphemes.push(g);
          }
        }
        this.targetText = nextText;
      } else {
        const nextGraphemes = splitGraphemes(nextText);
        if (prevText.length > 0) {
          // Compute shared grapheme prefix when text is edited/replaced
          let shared = 0;
          const limit = Math.min(this.shownCount, this.graphemes.length, nextGraphemes.length);
          while (shared < limit && this.graphemes[shared] === nextGraphemes[shared]) {
            shared += 1;
          }
          this.shownCount = shared;
        }
        this.targetText = nextText;
        this.graphemes = nextGraphemes;
      }
    }

    if (!this.shouldAnimate || hidden) {
      this.shownCount = this.graphemes.length;
    } else if (this.shownCount > this.graphemes.length) {
      this.shownCount = this.graphemes.length;
    }

    return this.state;
  }

  step(elapsedMs = 16.67, hidden = false): SmoothRevealFrame {
    if (!this.shouldAnimate || hidden) {
      return this.snap();
    }
    const remaining = this.graphemes.length - this.shownCount;
    if (remaining <= 0) {
      return this.state;
    }
    const advance = computeRevealStep(remaining, elapsedMs);
    this.shownCount = Math.min(this.graphemes.length, this.shownCount + advance);
    return this.state;
  }
}

/**
 * React hook providing 60fps requestAnimationFrame-paced smooth text reveal
 * for both external harness streams and built-in model streams.
 *
 * - Restored historical turns pass `animateReveal = false` for instant 100% render.
 * - Live turns pass `animateReveal = true` so large bursts or completed chunks
 *   still glide smoothly onto screen instead of popping in abruptly.
 * - Immediately snaps when `document.hidden === true` so background tabs use zero CPU.
 * - Never splits CJK characters or multi-codepoint emojis mid-grapheme.
 */
export function useSmoothStreamText(
  text: string,
  active: boolean,
  animateReveal = active,
): { displayText: string; isRevealing: boolean } {
  const shouldAnimate = active || animateReveal;
  const shouldAnimateRef = useRef(shouldAnimate);
  shouldAnimateRef.current = shouldAnimate;
  const revealerRef = useRef<SmoothStreamRevealer | null>(null);
  const rafRef = useRef<number | null>(null);
  const lastFrameTsRef = useRef<number | null>(null);
  const [rendered, setRendered] = useState<string>(() => (shouldAnimate ? '' : text));

  if (!revealerRef.current) {
    revealerRef.current = new SmoothStreamRevealer(text, active, animateReveal);
  }

  useEffect(
    () => () => {
      if (rafRef.current !== null && typeof window !== 'undefined') {
        window.cancelAnimationFrame(rafRef.current);
      }
      rafRef.current = null;
      lastFrameTsRef.current = null;
    },
    [],
  );

  useEffect(() => {
    const revealer = revealerRef.current!;
    const stopRaf = () => {
      if (rafRef.current !== null && typeof window !== 'undefined') {
        window.cancelAnimationFrame(rafRef.current);
      }
      rafRef.current = null;
      lastFrameTsRef.current = null;
    };

    const isHidden = typeof document !== 'undefined' && Boolean(document.hidden);
    const frame = revealer.update(text, active, isHidden, animateReveal);
    setRendered(prev => (prev === frame.text ? prev : frame.text));

    if (!shouldAnimate || isHidden || frame.done || typeof window === 'undefined') {
      stopRaf();
      return;
    }

    const tick = (now: number) => {
      rafRef.current = null;
      const hiddenNow = typeof document !== 'undefined' && Boolean(document.hidden);
      const elapsed =
        lastFrameTsRef.current === null ? 16.67 : Math.max(4, now - lastFrameTsRef.current);
      lastFrameTsRef.current = now;
      const next = revealer.step(elapsed, hiddenNow);
      setRendered(prev => (prev === next.text ? prev : next.text));
      if (!next.done && shouldAnimateRef.current && !hiddenNow) {
        rafRef.current = window.requestAnimationFrame(tick);
      } else {
        lastFrameTsRef.current = null;
      }
    };

    if (rafRef.current === null) {
      rafRef.current = window.requestAnimationFrame(tick);
    }
  }, [text, active, animateReveal, shouldAnimate]);

  useEffect(() => {
    if (!shouldAnimate || typeof document === 'undefined') return undefined;
    const onVisibility = () => {
      if (document.hidden && revealerRef.current) {
        if (rafRef.current !== null && typeof window !== 'undefined') {
          window.cancelAnimationFrame(rafRef.current);
          rafRef.current = null;
        }
        lastFrameTsRef.current = null;
        const snapped = revealerRef.current.snap();
        setRendered(snapped.text);
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => document.removeEventListener('visibilitychange', onVisibility);
  }, [shouldAnimate]);

  if (!shouldAnimate || typeof window === 'undefined') {
    return { displayText: text, isRevealing: false };
  }

  const displayText = rendered;
  const isRevealing = displayText.length < text.length;
  return { displayText, isRevealing };
}
