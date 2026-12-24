//! Track 11A: Cross-track echo & cross-talk suppression for dual-track meeting audio.
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

pub const ECHO_WINDOW_MS: i64 = 15_000;
pub const ECHO_OVERLAP_MS: i64 = 4_500;
pub const ECHO_HIGH_OVERLAP_THRESHOLD: f32 = 0.72;
pub const ECHO_MED_OVERLAP_THRESHOLD: f32 = 0.55;
pub const ECHO_RMS_RATIO_THRESHOLD: f32 = 0.65;
const MAX_REMOTE_WINDOW_ITEMS: usize = 128;

#[derive(Debug, Clone)]
struct RemoteSegment {
    captured_at_ms: i64,
    rms: f32,
    tokens: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EchoSuppressionMatch {
    pub overlap_score: f32,
    pub rms_ratio: f32,
}

pub fn pcm_rms(pcm: &[f32]) -> f32 {
    if pcm.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = pcm.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum_sq / pcm.len() as f64).sqrt() as f32
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

/// Normalize CJK characters and ASCII alphanumeric words into comparable tokens.
pub fn normalize_echo_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut ascii_buf = String::new();
    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.is_empty() {
            out.push(std::mem::take(buf));
        }
    };
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            ascii_buf.push(ch.to_ascii_lowercase());
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut tokens);
            tokens.push(ch.to_string());
        } else {
            flush_ascii(&mut ascii_buf, &mut tokens);
        }
    }
    flush_ascii(&mut ascii_buf, &mut tokens);
    tokens
}

/// Compute token Jaccard & containment overlap score (`[0.0, 1.0]`).
pub fn token_overlap_score(local: &[String], remote: &[String]) -> f32 {
    if local.is_empty() || remote.is_empty() {
        return 0.0;
    }
    let mut remote_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for tok in remote {
        *remote_counts.entry(tok.as_str()).or_insert(0) += 1;
    }
    let mut inter = 0usize;
    for tok in local {
        if let Some(cnt) = remote_counts.get_mut(tok.as_str())
            && *cnt > 0
        {
            *cnt -= 1;
            inter += 1;
        }
    }
    let union = local.len().saturating_add(remote.len()).saturating_sub(inter).max(1);
    let jaccard = inter as f32 / union as f32;
    let containment = if local.len() >= 3 {
        inter as f32 / local.len() as f32
    } else {
        jaccard
    };
    jaccard.max(containment)
}

#[derive(Default)]
pub struct MeetingEchoSuppressor {
    window: Mutex<VecDeque<RemoteSegment>>,
    suppressed_count: AtomicU64,
}

impl MeetingEchoSuppressor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn suppressed_count(&self) -> u64 {
        self.suppressed_count.load(Ordering::Acquire)
    }

    pub fn clear_window(&self) {
        if let Ok(mut q) = self.window.lock() {
            q.clear();
        }
    }

    pub fn reset_for_new_meeting(&self) {
        self.clear_window();
        self.suppressed_count.store(0, Ordering::Release);
    }

    fn prune_locked(q: &mut VecDeque<RemoteSegment>, now_ms: i64) {
        while let Some(front) = q.front() {
            if now_ms.saturating_sub(front.captured_at_ms) > ECHO_WINDOW_MS {
                q.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn record_remote(&self, captured_at_ms: i64, rms: f32, text: &str) {
        let tokens = normalize_echo_tokens(text);
        if tokens.is_empty() {
            return;
        }
        if let Ok(mut q) = self.window.lock() {
            Self::prune_locked(&mut q, captured_at_ms);
            q.push_back(RemoteSegment {
                captured_at_ms,
                rms: rms.max(0.0),
                tokens,
            });
            while q.len() > MAX_REMOTE_WINDOW_ITEMS {
                q.pop_front();
            }
        }
    }

    /// Check whether a local mic segment is speaker-bleed echo from a recent remote segment.
    pub fn check_and_suppress_local(
        &self,
        local_at_ms: i64,
        local_rms: f32,
        local_text: &str,
    ) -> Option<EchoSuppressionMatch> {
        let local_tokens = normalize_echo_tokens(local_text);
        if local_tokens.is_empty() {
            return None;
        }
        let Ok(mut q) = self.window.lock() else {
            return None;
        };
        Self::prune_locked(&mut q, local_at_ms);
        let mut best: Option<EchoSuppressionMatch> = None;
        for rem in q.iter() {
            if (local_at_ms - rem.captured_at_ms).abs() > ECHO_OVERLAP_MS {
                continue;
            }
            let overlap = token_overlap_score(&local_tokens, &rem.tokens);
            let rms_ratio = if rem.rms > 1e-4 {
                local_rms.max(0.0) / rem.rms
            } else {
                1.0
            };
            let matched = overlap >= ECHO_HIGH_OVERLAP_THRESHOLD
                || (overlap >= ECHO_MED_OVERLAP_THRESHOLD
                    && rem.rms > 1e-4
                    && local_rms < rem.rms * ECHO_RMS_RATIO_THRESHOLD);
            if matched && best.as_ref().is_none_or(|b| overlap > b.overlap_score) {
                best = Some(EchoSuppressionMatch {
                    overlap_score: overlap,
                    rms_ratio,
                });
            }
        }
        if best.is_some() {
            self.suppressed_count.fetch_add(1, Ordering::AcqRel);
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_full_and_attenuated_echo_preserves_barge_in_and_expires_15s_window() {
        let sup = MeetingEchoSuppressor::new();
        let t0 = 1_700_000_000_000i64;
        sup.record_remote(t0, 0.25, "今天下午三点同步阿波罗三号里程碑和接口验收。");

        // 1. Full/high-overlap echo bleed within 4.5s is suppressed even at similar RMS.
        let hit1 = sup.check_and_suppress_local(
            t0 + 1_200,
            0.22,
            "今天下午三点同步阿波罗三号里程碑和接口验收",
        );
        assert!(hit1.is_some());
        assert!(hit1.unwrap().overlap_score >= ECHO_HIGH_OVERLAP_THRESHOLD);
        assert_eq!(sup.suppressed_count(), 1);

        // 2. Partial/attenuated echo bleed (>= 0.55 overlap + local_rms < 0.65 * remote_rms) is suppressed.
        let hit2 = sup.check_and_suppress_local(
            t0 + 2_500,
            0.10, // 0.10 < 0.25 * 0.65 = 0.1625
            "下午三点同步阿波罗三号里程碑确认一下",
        );
        assert!(hit2.is_some());
        assert_eq!(sup.suppressed_count(), 2);

        // 3. Genuine simultaneous local barge-in (distinct words) is preserved!
        let barge = sup.check_and_suppress_local(
            t0 + 900,
            0.24,
            "收到，我这边马上发最新版测试报告给陈明远。",
        );
        assert!(barge.is_none(), "genuine simultaneous local speech must not be suppressed");
        assert_eq!(sup.suppressed_count(), 2);

        // 4. Outside 4.5s overlap window (same text repeated by user 6s later) is preserved.
        let later = sup.check_and_suppress_local(
            t0 + 6_000,
            0.12,
            "今天下午三点同步阿波罗三号里程碑和接口验收",
        );
        assert!(later.is_none());

        // 5. After 15s rolling window expiry, old remote entries are pruned cleanly.
        let expired = sup.check_and_suppress_local(
            t0 + ECHO_WINDOW_MS + 500,
            0.05,
            "今天下午三点同步阿波罗三号里程碑和接口验收",
        );
        assert!(expired.is_none());
        assert!(sup.window.lock().unwrap().is_empty());
    }
}
