//! Multi-signal perceptual frame fingerprinting and rolling deduplication.
//!
//! Collapses static frames, blinking carets, status-bar clock ticks, and rapid
//! A -> B -> A tab bounces while reliably detecting incremental body edits and
//! major visual/layout transitions.
use crate::{ScreenError, text_parser::decode_png};
use std::collections::VecDeque;

const TILE_COLS: usize = 8;
const TILE_ROWS: usize = 6;
const TILE_COUNT: usize = TILE_COLS * TILE_ROWS;

/// Compact, stack-allocated perceptual descriptor of a captured window frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSignature {
    pub width: u32,
    pub height: u32,
    /// Box-averaged 9x8 full-frame difference hash.
    pub full_dhash: u64,
    /// Box-averaged 9x8 inner-body difference hash (excludes top chrome & bottom statusbar).
    pub body_dhash: u64,
    /// 8x6 coarse tile mean luminance (0..=255).
    pub tile_luma: [u8; TILE_COUNT],
    /// 8x6 coarse tile local contrast / text-edge energy (0..=255).
    pub tile_contrast: [u8; TILE_COUNT],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameDiff {
    pub resolution_changed: bool,
    pub full_dhash_dist: u32,
    pub body_dhash_dist: u32,
    pub changed_tiles: u8,
    pub body_changed_tiles: u8,
    pub max_body_delta: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameTransition {
    /// Identical or minor cursor/caret/clock/chrome flicker — skip OCR & storage.
    StaticOrFlicker(FrameDiff),
    /// Matches a recently accepted frame in the active window (e.g. A -> B -> A bounce).
    RecentDuplicate { matched_age_ms: u64, diff: FrameDiff },
    /// Meaningful body text or scroll change without major layout shift (OCR yes, VLM no).
    IncrementalUpdate(FrameDiff),
    /// Significant visual/layout/slide/chart shift (OCR yes, keyframe/VLM yes).
    MajorVisualShift(FrameDiff),
}

impl FrameTransition {
    pub fn should_skip(&self) -> bool {
        matches!(self, Self::StaticOrFlicker(_) | Self::RecentDuplicate { .. })
    }

    pub fn is_visual_delta(&self) -> bool {
        matches!(self, Self::MajorVisualShift(_))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DedupTelemetry {
    pub evaluated: u64,
    pub suppressed_static: u64,
    pub suppressed_recent_duplicate: u64,
    pub accepted_incremental: u64,
    pub accepted_major_shift: u64,
}

impl DedupTelemetry {
    pub fn suppressed_total(&self) -> u64 {
        self.suppressed_static + self.suppressed_recent_duplicate
    }

    pub fn dedup_ratio(&self) -> f32 {
        if self.evaluated == 0 {
            0.0
        } else {
            self.suppressed_total() as f32 / self.evaluated as f32
        }
    }
}

#[inline]
fn rgb_luma(rgba: &[u8], idx: usize) -> u16 {
    (u16::from(rgba[idx]) * 77 + u16::from(rgba[idx + 1]) * 150 + u16::from(rgba[idx + 2]) * 29)
        >> 8
}

/// Computes a box-averaged 9x8 difference hash over the sub-rectangle `[x0..x1, y0..y1)`.
fn box_dhash_region(
    rgba: &[u8],
    width: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) -> u64 {
    let rw = x1.saturating_sub(x0).max(1);
    let rh = y1.saturating_sub(y0).max(1);
    let mut grid = [0u16; 72];
    for gy in 0..8usize {
        let cy0 = y0 + gy * rh / 8;
        let cy1 = (y0 + (gy + 1) * rh / 8).max(cy0 + 1).min(y1);
        let step_y = ((cy1 - cy0) / 4).max(1);
        for gx in 0..9usize {
            let cx0 = x0 + gx * rw / 9;
            let cx1 = (x0 + (gx + 1) * rw / 9).max(cx0 + 1).min(x1);
            let step_x = ((cx1 - cx0) / 4).max(1);
            let mut sum = 0u32;
            let mut count = 0u32;
            let mut y = cy0;
            while y < cy1 {
                let row_off = y * width;
                let mut x = cx0;
                while x < cx1 {
                    sum += u32::from(rgb_luma(rgba, (row_off + x) * 4));
                    count += 1;
                    x += step_x;
                }
                y += step_y;
            }
            grid[gy * 9 + gx] = if count == 0 { 0 } else { (sum / count) as u16 };
        }
    }
    let mut hash = 0u64;
    let mut bit = 0u32;
    for gy in 0..8usize {
        for gx in 0..8usize {
            if grid[gy * 9 + gx] > grid[gy * 9 + gx + 1] {
                hash |= 1u64 << bit;
            }
            bit += 1;
        }
    }
    hash
}

impl FrameSignature {
    pub fn from_rgba(rgba: &[u8], width: u32, height: u32) -> Result<Self, ScreenError> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(ScreenError::Invalid)?;
        if width == 0 || height == 0 || rgba.len() != expected {
            return Err(ScreenError::Invalid);
        }
        let w = width as usize;
        let h = height as usize;

        let full_dhash = box_dhash_region(rgba, w, 0, 0, w, h);

        // Inner body viewport excludes top ~10% (titlebar/tabs/spinners),
        // bottom ~8% (statusbar/clock), and ~4% side margins (scrollbars).
        let (bx0, bx1) = if w >= 64 {
            let margin = w * 4 / 100;
            (margin, w.saturating_sub(margin).max(margin + 1))
        } else {
            (0, w)
        };
        let (by0, by1) = if h >= 64 {
            let top_margin = h * 10 / 100;
            let bot_margin = h * 8 / 100;
            (top_margin, h.saturating_sub(bot_margin).max(top_margin + 1))
        } else {
            (0, h)
        };
        let body_dhash = box_dhash_region(rgba, w, bx0, by0, bx1, by1);

        let mut tile_luma = [0u8; TILE_COUNT];
        let mut tile_contrast = [0u8; TILE_COUNT];

        for ty in 0..TILE_ROWS {
            let y0 = ty * h / TILE_ROWS;
            let y1 = ((ty + 1) * h / TILE_ROWS).max(y0 + 1).min(h);
            let step_y = ((y1 - y0) / 6).max(1);
            for tx in 0..TILE_COLS {
                let x0 = tx * w / TILE_COLS;
                let x1 = ((tx + 1) * w / TILE_COLS).max(x0 + 1).min(w);
                let step_x = ((x1 - x0) / 6).max(1);

                let mut luma_sum = 0u32;
                let mut diff_sum = 0u32;
                let mut count = 0u32;
                let mut edge_count = 0u32;
                let mut y = y0;
                while y < y1 {
                    let row_off = y * w;
                    let mut x = x0;
                    let mut prev_luma: Option<u16> = None;
                    while x < x1 {
                        let l = rgb_luma(rgba, (row_off + x) * 4);
                        luma_sum += u32::from(l);
                        count += 1;
                        if let Some(prev) = prev_luma {
                            diff_sum += u32::from(l.abs_diff(prev));
                            edge_count += 1;
                        }
                        prev_luma = Some(l);
                        x += step_x;
                    }
                    y += step_y;
                }
                let idx = ty * TILE_COLS + tx;
                tile_luma[idx] = if count == 0 {
                    0
                } else {
                    (luma_sum / count).min(255) as u8
                };
                tile_contrast[idx] = if edge_count == 0 {
                    0
                } else {
                    (diff_sum / edge_count).min(255) as u8
                };
            }
        }

        Ok(Self {
            width,
            height,
            full_dhash,
            body_dhash,
            tile_luma,
            tile_contrast,
        })
    }

    pub fn from_png(png_bytes: &[u8]) -> Result<Self, ScreenError> {
        let (w, h, rgba) = decode_png(png_bytes)?;
        Self::from_rgba(&rgba, w, h)
    }

    pub fn diff(&self, other: &Self) -> FrameDiff {
        let resolution_changed = self.width != other.width || self.height != other.height;
        let full_dhash_dist = (self.full_dhash ^ other.full_dhash).count_ones();
        let body_dhash_dist = (self.body_dhash ^ other.body_dhash).count_ones();

        let mut changed_tiles = 0u8;
        let mut body_changed_tiles = 0u8;
        let mut max_body_delta = 0u8;

        for ty in 0..TILE_ROWS {
            for tx in 0..TILE_COLS {
                let idx = ty * TILE_COLS + tx;
                let luma_d = self.tile_luma[idx].abs_diff(other.tile_luma[idx]);
                let edge_d = self.tile_contrast[idx].abs_diff(other.tile_contrast[idx]);
                let combined = luma_d.max(edge_d.saturating_mul(2));
                let is_body = (1..TILE_ROWS - 1).contains(&ty) && (1..TILE_COLS - 1).contains(&tx);
                if combined >= 9 {
                    changed_tiles = changed_tiles.saturating_add(1);
                    if is_body {
                        body_changed_tiles = body_changed_tiles.saturating_add(1);
                    }
                }
                if is_body && combined > max_body_delta {
                    max_body_delta = combined;
                }
            }
        }

        FrameDiff {
            resolution_changed,
            full_dhash_dist,
            body_dhash_dist,
            changed_tiles,
            body_changed_tiles,
            max_body_delta,
        }
    }
}

/// Stateful per-session perceptual deduplicator with a bounded recent-frame ring.
pub struct PerceptualDeduplicator {
    max_history: usize,
    duplicate_ttl_ms: u64,
    last_accepted: Option<(FrameSignature, u64)>,
    recent: VecDeque<(FrameSignature, u64)>,
    telemetry: DedupTelemetry,
}

impl Default for PerceptualDeduplicator {
    fn default() -> Self {
        Self::new(6, 90_000)
    }
}

impl PerceptualDeduplicator {
    pub fn new(max_history: usize, duplicate_ttl_ms: u64) -> Self {
        let cap = max_history.clamp(1, 32);
        Self {
            max_history: cap,
            duplicate_ttl_ms: duplicate_ttl_ms.max(1_000),
            last_accepted: None,
            recent: VecDeque::with_capacity(cap),
            telemetry: DedupTelemetry::default(),
        }
    }

    pub fn telemetry(&self) -> DedupTelemetry {
        self.telemetry
    }

    pub fn reset(&mut self) {
        self.last_accepted = None;
        self.recent.clear();
    }

    fn is_static_or_flicker(diff: &FrameDiff) -> bool {
        !diff.resolution_changed
            && diff.body_dhash_dist <= 3
            && diff.full_dhash_dist <= 5
            && diff.body_changed_tiles <= 1
            && diff.max_body_delta < 16
    }

    fn is_major_shift(diff: &FrameDiff) -> bool {
        diff.resolution_changed
            || diff.body_dhash_dist >= 9
            || diff.full_dhash_dist >= 12
            || diff.body_changed_tiles >= 6
            || (diff.body_changed_tiles >= 4 && diff.max_body_delta >= 32)
    }

    /// Evaluates a candidate frame WITHOUT mutating accepted history until the
    /// caller confirms processing via `commit_accepted`.
    pub fn evaluate(&mut self, sig: &FrameSignature, now_ms: u64) -> FrameTransition {
        self.telemetry.evaluated += 1;

        while let Some((_, ts)) = self.recent.front() {
            if now_ms.saturating_sub(*ts) > self.duplicate_ttl_ms {
                self.recent.pop_front();
            } else {
                break;
            }
        }

        let Some((prev, _)) = self.last_accepted else {
            let initial = FrameDiff {
                resolution_changed: false,
                full_dhash_dist: 64,
                body_dhash_dist: 64,
                changed_tiles: TILE_COUNT as u8,
                body_changed_tiles: 24,
                max_body_delta: 255,
            };
            self.telemetry.accepted_major_shift += 1;
            return FrameTransition::MajorVisualShift(initial);
        };

        let diff = prev.diff(sig);
        if Self::is_static_or_flicker(&diff) {
            self.telemetry.suppressed_static += 1;
            return FrameTransition::StaticOrFlicker(diff);
        }

        // Check bounded recent ring for A -> B -> A tab bounce or popup dismiss.
        for (hist_sig, hist_ts) in self.recent.iter().rev() {
            let age = now_ms.saturating_sub(*hist_ts);
            if age > self.duplicate_ttl_ms {
                continue;
            }
            let hdiff = hist_sig.diff(sig);
            if Self::is_static_or_flicker(&hdiff) {
                self.telemetry.suppressed_recent_duplicate += 1;
                return FrameTransition::RecentDuplicate {
                    matched_age_ms: age,
                    diff: hdiff,
                };
            }
        }

        if Self::is_major_shift(&diff) {
            self.telemetry.accepted_major_shift += 1;
            FrameTransition::MajorVisualShift(diff)
        } else {
            self.telemetry.accepted_incremental += 1;
            FrameTransition::IncrementalUpdate(diff)
        }
    }

    /// Commits a frame signature after OCR/storage succeeds so transient
    /// failures never suppress a retry of the same frame.
    pub fn commit_accepted(&mut self, sig: FrameSignature, now_ms: u64) {
        self.last_accepted = Some((sig, now_ms));
        if self.recent.len() >= self.max_history {
            self.recent.pop_front();
        }
        self.recent.push_back((sig, now_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_solid_frame(w: u32, h: u32, bg: u8) -> Vec<u8> {
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[bg, bg, bg, 255]);
        }
        rgba
    }

    fn paint_rect(rgba: &mut [u8], w: u32, h: u32, x0: u32, y0: u32, rw: u32, rh: u32, luma: u8) {
        for y in y0..(y0 + rh).min(h) {
            for x in x0..(x0 + rw).min(w) {
                let i = ((y * w + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[luma, luma, luma, 255]);
            }
        }
    }

    fn make_document_frame(w: u32, h: u32, seed: u8) -> Vec<u8> {
        let mut rgba = make_solid_frame(w, h, 245);
        // Header chrome bar
        paint_rect(&mut rgba, w, h, 0, 0, w, h / 12, 42);
        // Bottom statusbar
        paint_rect(&mut rgba, w, h, 0, h - h / 14, w, h / 14, 36);
        // Simulated text paragraphs in body
        for line in 0..8u32 {
            let y = h / 6 + line * (h / 12);
            let width_factor = ((line as u8).wrapping_mul(37).wrapping_add(seed) % 5 + 3) as u32;
            paint_rect(
                &mut rgba,
                w,
                h,
                w / 8,
                y,
                (w * width_factor) / 10,
                6,
                25,
            );
        }
        rgba
    }

    #[test]
    fn suppresses_cursor_blink_and_statusbar_clock_updates() {
        let w = 640;
        let h = 480;
        let base = make_document_frame(w, h, 1);
        let sig_base = FrameSignature::from_rgba(&base, w, h).unwrap();

        // Simulate blinking cursor (2x14px) AND bottom-right clock tick (40x12px in statusbar).
        let mut flicker = base.clone();
        paint_rect(&mut flicker, w, h, 310, 140, 2, 14, 10);
        paint_rect(&mut flicker, w, h, w - 55, h - 22, 40, 12, 220);
        let sig_flicker = FrameSignature::from_rgba(&flicker, w, h).unwrap();

        let mut dedup = PerceptualDeduplicator::default();
        let t0 = dedup.evaluate(&sig_base, 1_000);
        assert!(t0.is_visual_delta());
        dedup.commit_accepted(sig_base, 1_000);

        let t1 = dedup.evaluate(&sig_flicker, 2_000);
        assert!(
            matches!(t1, FrameTransition::StaticOrFlicker(_)),
            "blinking cursor + statusbar clock must collapse as StaticOrFlicker, got {t1:?}"
        );
        assert!(t1.should_skip());
        assert_eq!(dedup.telemetry().suppressed_static, 1);
    }

    #[test]
    fn detects_major_shift_and_suppresses_tab_bounce_a_b_a() {
        let w = 640;
        let h = 480;
        let tab_a = make_document_frame(w, h, 3);
        let mut tab_b = make_solid_frame(w, h, 22); // dark-mode IDE / slide
        paint_rect(&mut tab_b, w, h, 40, 60, 220, 320, 65);
        paint_rect(&mut tab_b, w, h, 280, 90, 300, 280, 190);

        let sig_a = FrameSignature::from_rgba(&tab_a, w, h).unwrap();
        let sig_b = FrameSignature::from_rgba(&tab_b, w, h).unwrap();

        let mut dedup = PerceptualDeduplicator::default();
        assert!(dedup.evaluate(&sig_a, 1_000).is_visual_delta());
        dedup.commit_accepted(sig_a, 1_000);

        let shift_b = dedup.evaluate(&sig_b, 5_000);
        assert!(
            matches!(shift_b, FrameTransition::MajorVisualShift(_)),
            "switching to dark-mode layout must be MajorVisualShift, got {shift_b:?}"
        );
        dedup.commit_accepted(sig_b, 5_000);

        // Bounce right back to Tab A within 10s -> suppressed as RecentDuplicate!
        let bounce_a = dedup.evaluate(&sig_a, 12_000);
        assert!(
            matches!(bounce_a, FrameTransition::RecentDuplicate { .. }),
            "returning to identical Tab A within TTL must be RecentDuplicate, got {bounce_a:?}"
        );
        assert!(bounce_a.should_skip());
        assert_eq!(dedup.telemetry().suppressed_recent_duplicate, 1);

        // After TTL expires (100s later), Tab A is accepted again!
        let after_ttl = dedup.evaluate(&sig_a, 115_000);
        assert!(!after_ttl.should_skip());
    }

    #[test]
    fn uncommitted_failed_frame_is_not_suppressed_on_retry() {
        let w = 320;
        let h = 240;
        let a = make_document_frame(w, h, 5);
        let mut b = make_solid_frame(w, h, 30);
        paint_rect(&mut b, w, h, 40, 40, 220, 160, 210);
        let sig_a = FrameSignature::from_rgba(&a, w, h).unwrap();
        let sig_b = FrameSignature::from_rgba(&b, w, h).unwrap();

        let mut dedup = PerceptualDeduplicator::default();
        dedup.evaluate(&sig_a, 1_000);
        dedup.commit_accepted(sig_a, 1_000);

        // Frame B evaluated, OCR fails -> NOT committed.
        let first_try = dedup.evaluate(&sig_b, 2_000);
        assert!(!first_try.should_skip());
        // Retry of Frame B must STILL be accepted!
        let retry = dedup.evaluate(&sig_b, 3_000);
        assert!(!retry.should_skip());
    }
}
