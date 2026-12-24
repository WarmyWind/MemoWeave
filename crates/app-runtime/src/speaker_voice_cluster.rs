//! Multi-speaker segment embedding clustering (`说话人 A / B / C`) and speaker claim resolution.
use super::SpeakerVoice;
use crate::{
    kb_perception_store::{StoredSpeakerClaim, StoredSpeakerCluster, StoredSpeakerSegment},
    kb_store::{KbStore, now_ms},
    meeting_dual_track::{AudioTrackContext, default_track_speaker_label, extract_track_metadata, track_cluster_id},
};
use memoweave_ingestion::{EvidenceLocator, RepresentationView, SourceRecord};
use sha2::{Digest, Sha256};

pub(crate) const CLUSTER_COSINE_THRESHOLD: f32 = 0.72;
pub(crate) const INTRA_CLIP_MIN_SAMPLES: usize = 16_000 * 8;
pub(crate) const SLIDING_WIN_SAMPLES: usize = 16_000 * 3;
pub(crate) const SLIDING_HOP_SAMPLES: usize = 16_000 * 3 / 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowSpeakerSpan {
    pub start_sample: usize,
    pub end_sample: usize,
    pub cluster_id: String,
    pub cluster_label: String,
}

/// Slide a 3.0s window (1.5s hop) across a long >=8s clip and cluster each window independently,
/// coalescing adjacent windows assigned to the same speaker cluster.
#[cfg(test)]
pub(crate) fn segment_sliding_window_speakers<F>(
    kb: &KbStore,
    session_key: &str,
    pcm: &[f32],
    ts: i64,
    embed_fn: F,
) -> Vec<WindowSpeakerSpan>
where
    F: FnMut(&[f32]) -> Option<Vec<f32>>,
{
    segment_sliding_window_speakers_with_prefix(kb, session_key, pcm, ts, "spk", "", embed_fn)
}

pub(crate) fn segment_sliding_window_speakers_with_prefix<F>(
    kb: &KbStore,
    session_key: &str,
    pcm: &[f32],
    ts: i64,
    id_prefix: &str,
    label_prefix: &str,
    mut embed_fn: F,
) -> Vec<WindowSpeakerSpan>
where
    F: FnMut(&[f32]) -> Option<Vec<f32>>,
{
    if pcm.len() < SLIDING_WIN_SAMPLES {
        return Vec::new();
    }
    let mut spans: Vec<WindowSpeakerSpan> = Vec::new();
    let mut pos = 0usize;
    while pos + SLIDING_WIN_SAMPLES <= pcm.len() {
        let end = (pos + SLIDING_WIN_SAMPLES).min(pcm.len());
        if let Some(emb) = embed_fn(&pcm[pos..end])
            && let Some((cid, lbl, _)) = assign_embedding_to_cluster_with_prefix(
                kb,
                session_key,
                &emb,
                ts,
                id_prefix,
                label_prefix,
            )
        {
            if let Some(last) = spans.last_mut()
                && last.cluster_id == cid
            {
                last.end_sample = end;
            } else {
                spans.push(WindowSpeakerSpan {
                    start_sample: pos,
                    end_sample: end,
                    cluster_id: cid,
                    cluster_label: lbl,
                });
            }
        }
        pos += SLIDING_HOP_SAMPLES;
    }
    spans
}

pub(crate) fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0f64, 0.0f64, 0.0f64);
    for (&x, &y) in a.iter().zip(b.iter()) {
        let (xf, yf) = (f64::from(x), f64::from(y));
        dot += xf * yf;
        na += xf * xf;
        nb += yf * yf;
    }
    if na <= 1e-12 || nb <= 1e-12 {
        return 0.0;
    }
    (dot / (na.sqrt() * nb.sqrt())).clamp(-1.0, 1.0) as f32
}

pub(crate) fn l2_normalize(v: &mut [f32]) -> bool {
    let norm = v.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>().sqrt();
    if norm <= 1e-12 || !norm.is_finite() {
        return false;
    }
    for x in v.iter_mut() {
        *x = (f64::from(*x) / norm) as f32;
    }
    true
}

pub(crate) fn cluster_display_label(ordinal: u32) -> String {
    if ordinal < 26 {
        let ch = (b'A' + ordinal as u8) as char;
        format!("说话人 {ch}")
    } else {
        format!("说话人 {}", ordinal + 1)
    }
}

/// Pure-Rust 32-d L2-normalized log-band acoustic descriptor for 16 kHz mono PCM.
/// Used when the local CAM++ speaker ONNX worker is unavailable or not yet configured.
pub(crate) fn acoustic_voice_descriptor(pcm: &[f32]) -> Option<Vec<f32>> {
    if pcm.len() < 1600 {
        return None;
    }
    let rms = (pcm.iter().map(|&s| f64::from(s) * f64::from(s)).sum::<f64>() / pcm.len() as f64).sqrt();
    if rms < 1e-4 {
        return None;
    }
    let slice = &pcm[..pcm.len().min(48_000)];
    let n = slice.len();
    let mut feat = vec![0.0f32; 32];
    // 24 log-spaced voice frequency bands from 90 Hz to 3,800 Hz via Goertzel power.
    let f_min = 90.0f64;
    let f_max = 3800.0f64;
    let ratio = (f_max / f_min).powf(1.0 / 23.0);
    let win = 512usize.min(n);
    let step = (n / 8).max(win).min(n);
    let mut frames = 0usize;
    let mut pos = 0usize;
    while pos + win <= n && frames < 12 {
        let frame = &slice[pos..pos + win];
        let mut freq = f_min;
        for bin in 0..24 {
            let omega = 2.0 * std::f64::consts::PI * freq / 16_000.0;
            let coeff = 2.0 * omega.cos();
            let (mut s1, mut s2) = (0.0f64, 0.0f64);
            for (i, &sample) in frame.iter().enumerate() {
                let hann = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / win as f64).cos();
                let s0 = f64::from(sample) * hann + coeff * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let power = (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0);
            feat[bin] += (1.0 + power).ln() as f32;
            freq *= ratio;
        }
        frames += 1;
        pos += step;
    }
    if frames > 0 {
        for v in &mut feat[..24] {
            *v /= frames as f32;
        }
    }
    // 8 temporal/spectral summary dimensions (ZCR, crest, band-ratio slopes).
    let zcr = slice
        .windows(2)
        .filter(|w| (w[0] >= 0.0) != (w[1] >= 0.0))
        .count() as f32
        / n as f32;
    let low_e: f32 = feat[0..8].iter().sum::<f32>() / 8.0;
    let mid_e: f32 = feat[8..16].iter().sum::<f32>() / 8.0;
    let high_e: f32 = feat[16..24].iter().sum::<f32>() / 8.0;
    let denom = (low_e + mid_e + high_e).max(1e-4);
    feat[24] = zcr * 4.0;
    feat[25] = low_e / denom;
    feat[26] = mid_e / denom;
    feat[27] = high_e / denom;
    feat[28] = (mid_e - low_e) / denom;
    feat[29] = (high_e - mid_e) / denom;
    feat[30] = (rms as f32).ln_1p();
    feat[31] = slice.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    l2_normalize(&mut feat).then_some(feat)
}

#[cfg(test)]
pub(crate) fn assign_embedding_to_cluster(
    kb: &KbStore,
    session_key: &str,
    embedding: &[f32],
    ts: i64,
) -> Option<(String, String, Option<(String, String)>)> {
    assign_embedding_to_cluster_with_prefix(kb, session_key, embedding, ts, "spk", "")
}

pub(crate) fn assign_embedding_to_cluster_with_prefix(
    kb: &KbStore,
    session_key: &str,
    embedding: &[f32],
    ts: i64,
    id_prefix: &str,
    label_prefix: &str,
) -> Option<(String, String, Option<(String, String)>)> {
    if embedding.is_empty() {
        return None;
    }
    let dims = embedding.len() as u32;
    let existing = kb.list_speaker_clusters_for_session(session_key, dims).ok()?;
    let mut best: Option<(f32, StoredSpeakerCluster)> = None;
    for c in &existing {
        let sim = cosine_similarity(&c.centroid, embedding);
        if sim >= CLUSTER_COSINE_THRESHOLD && best.as_ref().is_none_or(|(bs, _)| sim > *bs) {
            best = Some((sim, c.clone()));
        }
    }
    if let Some((_, mut matched)) = best {
        let count = matched.sample_count.max(1) as f32;
        let next_count = matched.sample_count.saturating_add(1);
        for (dst, &src) in matched.centroid.iter_mut().zip(embedding.iter()) {
            *dst = (*dst * count + src) / (count + 1.0);
        }
        l2_normalize(&mut matched.centroid);
        matched.sample_count = next_count;
        matched.updated_ms = ts;
        kb.upsert_speaker_cluster(&matched).ok()?;
        let claimed = matched
            .claimed_person_id
            .zip(matched.claimed_person_name);
        return Some((matched.cluster_id, matched.label, claimed));
    }
    let ordinal = existing.len() as u32;
    let base_label = cluster_display_label(ordinal);
    let label = if label_prefix.is_empty() {
        base_label
    } else {
        format!("{label_prefix}{base_label}")
    };
    let cluster_id = format!("{id_prefix}-{session_key}-{}", ordinal + 1);
    let mut centroid = embedding.to_vec();
    l2_normalize(&mut centroid);
    let created = StoredSpeakerCluster {
        cluster_id: cluster_id.clone(),
        session_key: session_key.to_owned(),
        ordinal,
        label: label.clone(),
        dims,
        centroid,
        sample_count: 1,
        claimed_person_id: None,
        claimed_person_name: None,
        created_ms: ts,
        updated_ms: ts,
    };
    kb.upsert_speaker_cluster(&created).ok()?;
    Some((cluster_id, label, None))
}

fn session_date_key(timestamp_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(timestamp_ms)
        .unwrap_or_else(chrono::Utc::now)
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y%m%d")
        .to_string()
}

fn short_source_hash(source_key: &str) -> String {
    let hex = format!("{:x}", Sha256::digest(source_key.as_bytes()));
    hex.chars().take(10).collect()
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedUnitSpeaker {
    pub claimed_person: Option<(String, String)>,
    pub speaker_label: Option<String>,
    pub speaker_cluster_id: Option<String>,
    pub speaker_claimed: Option<bool>,
    pub track_role: Option<String>,
}

pub(crate) fn resolve_unit_speaker(
    kb: Option<&KbStore>,
    source_key: &str,
    unit_index: u32,
    is_audio: bool,
    matched_person_name: Option<&str>,
    matched_user_confirmed: bool,
    track_ctx: &AudioTrackContext,
) -> ResolvedUnitSpeaker {
    if !is_audio {
        return ResolvedUnitSpeaker::default();
    }
    let segments = kb
        .and_then(|s| s.list_speaker_segments_for_source(source_key).ok())
        .unwrap_or_default();
    let seg = segments.into_iter().find(|s| s.unit_index == unit_index);
    let claims = kb
        .and_then(|s| s.list_speaker_claims_for_source(source_key).ok())
        .unwrap_or_default();
    let unit_claim = claims.iter().find(|c| c.unit_index == Some(unit_index)).cloned();
    let seg_cluster = seg
        .as_ref()
        .map(|s| s.speaker_cluster_id.clone())
        .or_else(|| track_cluster_id(track_ctx.track_role.as_deref(), track_ctx.meeting_app.as_deref()));
    let cluster_claim: Option<StoredSpeakerClaim> = seg_cluster
        .as_deref()
        .and_then(|cid| kb.and_then(|s| s.find_speaker_claim_for_cluster(cid).ok()).flatten());
    let source_claim = claims
        .iter()
        .find(|c| c.unit_index.is_none() && c.speaker_cluster_id.is_none())
        .cloned();
    let eff_role = seg
        .as_ref()
        .and_then(|s| s.track_role.clone())
        .or_else(|| track_ctx.track_role.clone());
    if let Some(claim) = unit_claim.or(cluster_claim).or(source_claim) {
        return ResolvedUnitSpeaker {
            claimed_person: Some((claim.person_id, claim.person_name.clone())),
            speaker_label: Some(claim.person_name),
            speaker_cluster_id: seg_cluster.or(claim.speaker_cluster_id),
            speaker_claimed: Some(true),
            track_role: eff_role,
        };
    }
    if let Some(name) = matched_person_name {
        let label = if eff_role.as_deref() == Some("remote") && !name.starts_with("远端 · ") {
            format!("远端 · {name}")
        } else {
            name.to_owned()
        };
        return ResolvedUnitSpeaker {
            claimed_person: None,
            speaker_label: Some(label),
            speaker_cluster_id: seg_cluster,
            speaker_claimed: Some(matched_user_confirmed),
            track_role: eff_role,
        };
    }
    if eff_role.as_deref() == Some("local")
        && let Some(track_lbl) = default_track_speaker_label(
            Some("local"),
            seg.as_ref()
                .and_then(|s| s.meeting_app.as_deref())
                .or(track_ctx.meeting_app.as_deref()),
            None,
        )
    {
        return ResolvedUnitSpeaker {
            claimed_person: None,
            speaker_label: Some(track_lbl),
            speaker_cluster_id: seg_cluster,
            speaker_claimed: Some(false),
            track_role: eff_role,
        };
    }
    if let Some(s) = seg {
        return ResolvedUnitSpeaker {
            claimed_person: None,
            speaker_label: Some(s.cluster_label),
            speaker_cluster_id: Some(s.speaker_cluster_id),
            speaker_claimed: Some(false),
            track_role: s.track_role.or(eff_role),
        };
    }
    if let Some(track_lbl) =
        default_track_speaker_label(eff_role.as_deref(), track_ctx.meeting_app.as_deref(), None)
    {
        return ResolvedUnitSpeaker {
            claimed_person: None,
            speaker_label: Some(track_lbl),
            speaker_cluster_id: seg_cluster,
            speaker_claimed: Some(false),
            track_role: eff_role,
        };
    }
    ResolvedUnitSpeaker {
        claimed_person: None,
        speaker_label: Some("说话人 A".into()),
        speaker_cluster_id: Some(format!("spk-src-{}", short_source_hash(source_key))),
        speaker_claimed: Some(false),
        track_role: None,
    }
}

/// Resolve deduplicated claimed speaker name(s) for an audio event when its top-level `actor`
/// is missing, empty, or `"尚未确认"` (`R31-02`).
pub(crate) fn resolve_claimed_actor(
    kb: Option<&KbStore>,
    source_keys: &[String],
    sources: &[memoweave_desktop::DetailSource],
) -> Option<memoweave_desktop::DetailPerson> {
    let mut names: Vec<String> = Vec::new();
    let mut first_id: Option<memoweave_domain::EntityId> = None;
    let mut push_claimed = |raw_name: &str, eid: Option<memoweave_domain::EntityId>, pid_key: &str| {
        let clean = raw_name.trim();
        if clean.is_empty() || clean == "尚未确认" {
            return;
        }
        if !names.iter().any(|existing| existing == clean) {
            if first_id.is_none() {
                first_id = eid.or_else(|| {
                    memoweave_domain::EntityId::try_from(
                        crate::event_details::stable_id(&("spk-actor", pid_key)).as_uuid(),
                    )
                    .ok()
                });
            }
            names.push(clean.to_owned());
        }
    };
    for src in sources {
        for unit in &src.units {
            if unit.speaker_claimed != Some(true) {
                continue;
            }
            if let Some(ref spk) = unit.speaker {
                push_claimed(&spk.name, Some(spk.id), &spk.name);
            } else if let Some(ref lbl) = unit.speaker_label {
                push_claimed(lbl, None, lbl);
            }
        }
    }
    if let Some(store) = kb {
        for raw_key in source_keys {
            let key = raw_key.trim().strip_prefix("source:").unwrap_or(raw_key.trim());
            let mut claims = store.list_speaker_claims_for_source(key).unwrap_or_default();
            // Keep chronological claim order (oldest first) for stable multi-speaker display.
            claims.reverse();
            for c in &claims {
                let eid = crate::desktop_root::people::parse_entity_node_id(&c.person_id);
                push_claimed(&c.person_name, eid, &c.person_id);
            }
            for seg in store.list_speaker_segments_for_source(key).unwrap_or_default() {
                if let Ok(Some(c)) = store.find_speaker_claim_for_cluster(&seg.speaker_cluster_id) {
                    let eid = crate::desktop_root::people::parse_entity_node_id(&c.person_id);
                    push_claimed(&c.person_name, eid, &c.person_id);
                }
            }
        }
    }
    if names.is_empty() {
        return None;
    }
    Some(memoweave_desktop::DetailPerson {
        id: first_id.unwrap_or_else(memoweave_domain::EntityId::new),
        name: names.join("、"),
        status: "user_claimed".into(),
    })
}

impl SpeakerVoice {
    pub(crate) fn cluster_captured_segments(
        &self,
        source: &SourceRecord,
        view: &RepresentationView,
        capture_pcm: &[f32],
    ) {
        let Some(kb) = self.details.kb.as_deref() else {
            return;
        };
        let source_key = source.source.idempotency_key();
        let track_ctx = extract_track_metadata(Some(view));
        let session_key = session_date_key(source.time.captured_at.utc.timestamp_millis());
        let ts = now_ms();
        let non_empty: Vec<(usize, &memoweave_ingestion::ParsedUnit)> = view
            .units
            .iter()
            .enumerate()
            .filter(|(_, u)| !u.text.trim().is_empty())
            .collect();
        let total_chars: usize = non_empty
            .iter()
            .map(|(_, u)| u.text.chars().count().max(1))
            .sum::<usize>()
            .max(1);
        let mut char_cursor = 0usize;
        let is_remote = track_ctx.track_role.as_deref() == Some("remote");
        let cluster_session_key = if is_remote {
            format!("remote-{session_key}")
        } else {
            session_key.clone()
        };
        let (id_prefix, label_prefix) = if is_remote {
            ("remote-spk", "远端 · ")
        } else {
            ("spk", "")
        };
        for (idx, unit) in &non_empty {
            let unit_chars = unit.text.chars().count().max(1);
            if track_ctx.track_role.as_deref() == Some("local") {
                let cid = track_cluster_id(Some("local"), track_ctx.meeting_app.as_deref())
                    .unwrap_or_else(|| "track:local".into());
                let lbl =
                    default_track_speaker_label(Some("local"), track_ctx.meeting_app.as_deref(), None)
                        .unwrap_or_else(|| "我方".into());
                let _ = kb.upsert_speaker_segment(&StoredSpeakerSegment {
                    source_id: source_key.clone(),
                    unit_index: *idx as u32,
                    speaker_cluster_id: cid,
                    cluster_label: lbl,
                    track_role: Some("local".into()),
                    meeting_app: track_ctx.meeting_app.clone(),
                    updated_ms: ts,
                });
                char_cursor += unit_chars;
                continue;
            }
            let explicit_slice = match &unit.audio_range {
                Some(EvidenceLocator::Audio {
                    start_sample,
                    end_sample,
                    sample_rate: 16000,
                    channel: 0,
                }) => {
                    let s = (*start_sample as usize).min(capture_pcm.len());
                    let e = (*end_sample as usize).min(capture_pcm.len());
                    (e > s && (non_empty.len() == 1 || (e - s) < capture_pcm.len()))
                        .then_some(&capture_pcm[s..e])
                }
                _ => None,
            };
            let pcm_slice = if let Some(sl) = explicit_slice {
                sl
            } else if non_empty.len() > 1 && capture_pcm.len() >= 3200 {
                let s = (capture_pcm.len() * char_cursor) / total_chars;
                let e = ((capture_pcm.len() * (char_cursor + unit_chars)) / total_chars)
                    .max((s + 1600).min(capture_pcm.len()))
                    .min(capture_pcm.len());
                &capture_pcm[s..e]
            } else {
                capture_pcm
            };
            char_cursor += unit_chars;

            if non_empty.len() == 1 && pcm_slice.len() >= INTRA_CLIP_MIN_SAMPLES {
                let spans = segment_sliding_window_speakers_with_prefix(
                    kb,
                    &cluster_session_key,
                    pcm_slice,
                    ts,
                    id_prefix,
                    label_prefix,
                    |win| {
                        self.extract_local_embedding_best_effort(source, win)
                            .or_else(|| acoustic_voice_descriptor(win))
                    },
                );
                if !spans.is_empty() {
                    for (turn_off, span) in spans.into_iter().enumerate() {
                        let _ = kb.upsert_speaker_segment(&StoredSpeakerSegment {
                            source_id: source_key.clone(),
                            unit_index: (*idx + turn_off) as u32,
                            speaker_cluster_id: span.cluster_id,
                            cluster_label: span.cluster_label,
                            track_role: track_ctx.track_role.clone(),
                            meeting_app: track_ctx.meeting_app.clone(),
                            updated_ms: ts,
                        });
                    }
                    continue;
                }
            }
            let emb = self
                .extract_local_embedding_best_effort(source, pcm_slice)
                .or_else(|| acoustic_voice_descriptor(pcm_slice));
            let (cid, lbl) = if let Some(vec) = emb
                && let Some((cid, lbl, _)) = assign_embedding_to_cluster_with_prefix(
                    kb,
                    &cluster_session_key,
                    &vec,
                    ts,
                    id_prefix,
                    label_prefix,
                )
            {
                (cid, lbl)
            } else if is_remote {
                (
                    format!("remote-spk-src-{}", short_source_hash(&source_key)),
                    "远端 · 说话人 A".into(),
                )
            } else {
                (format!("spk-src-{}", short_source_hash(&source_key)), "说话人 A".into())
            };
            let _ = kb.upsert_speaker_segment(&StoredSpeakerSegment {
                source_id: source_key.clone(),
                unit_index: *idx as u32,
                speaker_cluster_id: cid,
                cluster_label: lbl,
                track_role: track_ctx.track_role.clone(),
                meeting_app: track_ctx.meeting_app.clone(),
                updated_ms: ts,
            });
        }
    }

    fn extract_local_embedding_best_effort(
        &self,
        source: &SourceRecord,
        pcm: &[f32],
    ) -> Option<Vec<f32>> {
        if !(16_000..=480_000).contains(&pcm.len()) {
            return None;
        }
        let (_, speaker) = self.models().ok()?;
        use base64::{Engine, engine::general_purpose::STANDARD};
        use memoweave_model_gateway::{
            Capability, InferenceInput, InferenceOutput, InferenceRequest, ModelProvider,
        };
        let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        let req = InferenceRequest {
            schema_version: 1,
            request_id: memoweave_domain::JobId::new(),
            capability: Capability::Speaker,
            model_identity: speaker.model_identity().into(),
            input_revision: source.revision.clone(),
            source: source.source.clone(),
            epochs: source.epochs.clone(),
            use_scope: source.use_scope.clone(),
            input: InferenceInput::Audio {
                pcm_f32_base64: STANDARD.encode(&bytes),
                sample_rate: 16000,
                channels: 1,
                offset_ms: 0,
            },
        };
        let res = speaker.infer(&req).ok()?;
        let InferenceOutput::Speaker { mut vector, .. } = res.output else {
            return None;
        };
        l2_normalize(&mut vector).then_some(vector)
    }

    /// Best-effort voiceprint enrollment when a user clicks 1-click speaker claim with
    /// `enroll_voiceprint = true`. Never fails the claim itself if models aren't configured or audio < 8s.
    pub(crate) fn enroll_claim_voiceprint_best_effort(
        &self,
        source_ref: &memoweave_domain::SourceRef,
        unit_index: Option<u32>,
        person_entity: memoweave_domain::EntityId,
    ) -> bool {
        use crate::{desktop_import_speech::bound, event_details::speaker_cluster, work_registry::WorkGate};
        use memoweave_domain::{JobId, RunId};
        use memoweave_identity::{
            PersonRef, SpeakerSegment, VoiceQuality,
            embedder::SpeakerEmbedder,
            enrollment::{EnrollmentCommand, EnrollmentConsent, EnrollmentRuntime, consent_text},
        };
        use memoweave_ingestion::{Availability, EvidenceRef, RepresentationExtension, TextArtifact};
        use memoweave_policy::UseScope;
        use std::sync::Arc;

        let Ok(state) = self.details.current() else { return false };
        if !(self.write)(&UseScope::LongTerm, &state.epochs) {
            return false;
        }
        let Ok(source) = self.details.sources.current(source_ref, &UseScope::LongTerm) else {
            return false;
        };
        if source.availability.raw != Availability::Available {
            return false;
        }
        let Ok(view) = self.details.sources.view(source_ref, &UseScope::LongTerm) else {
            return false;
        };
        let target_unit = unit_index
            .and_then(|idx| view.units.get(idx as usize))
            .or_else(|| view.units.iter().find(|u| u.audio_range.is_some()));
        let Some(locator @ EvidenceLocator::Audio { start_sample, end_sample, sample_rate: 16000, .. }) =
            target_unit.and_then(|u| u.audio_range.as_ref())
        else {
            return false;
        };
        if !(128_000..=480_000).contains(&end_sample.saturating_sub(*start_sample)) {
            return false;
        }
        let Ok((vad, speaker)) = self.models() else { return false };
        let person = PersonRef { entity_id: person_entity };
        let Ok(profile_id) = super::enrollment_profile_id(person) else { return false };
        let Ok(head) = self.store.enrollment_head(profile_id) else { return false };
        let Some(cluster) = speaker_cluster(source_ref, locator) else { return false };
        let evidence = EvidenceRef {
            source: source_ref.clone(),
            source_revision: source.revision.clone(),
            locator: locator.clone(),
        };
        let consent = EnrollmentConsent {
            action: if head.as_ref().is_some_and(|h| !h.enabled) { "reenroll_voice".into() } else { "enroll_voice".into() },
            person,
            segment: evidence.clone(),
            retain_original: false,
            allow_feature_long_term: true,
            single_speaker_confirmed: true,
        };
        let Ok((witness, epochs)) = self.inputs.publish_linked(
            "用户认领发言人并授权登记声纹",
            state.epochs.policy,
            vec![RepresentationExtension {
                namespace: "IDN.voice_consent".into(),
                schema_version: 1,
                artifact: TextArtifact::Excerpt,
                payload: serde_json::json!({}),
                dependencies: vec![evidence.clone()],
            }],
            |_| consent_text(&consent),
        ) else {
            return false;
        };
        let op_id = JobId::try_from(RunId::new().as_uuid()).unwrap_or_else(|_| JobId::new());
        let command = EnrollmentCommand {
            operation_id: op_id,
            profile_id,
            expected_profile: head.map(|h| h.revision),
            consent,
            consent_witness: witness,
            segment: SpeakerSegment {
                cluster,
                evidence,
                recording_device: source_ref.device_id,
                quality: VoiceQuality { voiced_ms: 0, snr_db: None, overlap: None, clipped_fraction: 0.0 },
            },
            input_scope: UseScope::LongTerm,
        };
        let write = self.write.clone();
        let live_epochs = epochs.clone();
        let gate: WorkGate = Arc::new(move || write(&UseScope::LongTerm, &live_epochs));
        self.works
            .execute(UseScope::LongTerm, gate, |work| {
                let bound_work = work.clone();
                let live: WorkGate = Arc::new(move || bound_work.is_live());
                let vad = bound(vad, &source, command.operation_id, &work, live.clone(), epochs.clone()).ok()?;
                let port = bound(speaker, &source, command.operation_id, &work, live.clone(), epochs).ok()?;
                let embedder = SpeakerEmbedder::new(Arc::new(port), 192).ok()?;
                self.admission
                    .execute("enroll", &command, Some(&source), live, || {
                        self.store.enroll_with_runtime(
                            &command,
                            EnrollmentRuntime {
                                embedder: &embedder,
                                vad: &vad,
                                decoder: self.decoder.as_deref(),
                                cancellation: work.cancellation(),
                            },
                        )
                    })
                    .ok()?
                    .ok()
            })
            .ok()
            .flatten()
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_root::DesktopRoot;
    use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest};
    use memoweave_domain::RunId;

    fn synth_tone(freq_hz: f32, samples: usize) -> Vec<f32> {
        (0..samples)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                0.3 * (2.0 * std::f32::consts::PI * freq_hz * t).sin()
                    + 0.15 * (2.0 * std::f32::consts::PI * freq_hz * 2.0 * t).sin()
            })
            .collect()
    }

    #[test]
    fn clusters_multi_speaker_embeddings_at_cosine_072_into_readable_labels() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetMemorySettings {},
            })
            .unwrap()
        else { panic!() };
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        })
        .unwrap();
        let kb = root.kb_store_for_test();

        let emb_a1 = vec![1.0f32, 0.0, 0.0, 0.0];
        let emb_a2 = vec![0.95f32, 0.3, 0.0, 0.0]; // cosine ~ 0.953 >= 0.72 -> same cluster A
        let emb_b1 = vec![0.0f32, 1.0, 0.0, 0.0]; // cosine ~ 0.15 < 0.72 -> new cluster B
        let emb_c1 = vec![0.0f32, 0.0, 1.0, 0.0]; // new cluster C

        let (id_a1, lbl_a1, _) = assign_embedding_to_cluster(&kb, "20261219", &emb_a1, 1000).unwrap();
        let (id_a2, lbl_a2, _) = assign_embedding_to_cluster(&kb, "20261219", &emb_a2, 2000).unwrap();
        let (id_b1, lbl_b1, _) = assign_embedding_to_cluster(&kb, "20261219", &emb_b1, 3000).unwrap();
        let (_id_c1, lbl_c1, _) = assign_embedding_to_cluster(&kb, "20261219", &emb_c1, 4000).unwrap();

        assert_eq!(lbl_a1, "说话人 A");
        assert_eq!(id_a1, id_a2);
        assert_eq!(lbl_a2, "说话人 A");
        assert_eq!(lbl_b1, "说话人 B");
        assert_ne!(id_a1, id_b1);
        assert_eq!(lbl_c1, "说话人 C");

        // Acoustic descriptor produces high self-similarity for same pitch voice.
        let v1 = acoustic_voice_descriptor(&synth_tone(140.0, 16_000)).unwrap();
        let v2 = acoustic_voice_descriptor(&synth_tone(142.0, 16_000)).unwrap();
        assert!(cosine_similarity(&v1, &v2) >= CLUSTER_COSINE_THRESHOLD);
    }

    fn synth_voice(freqs: &[f32], samples: usize) -> Vec<f32> {
        let scale = 0.45 / freqs.len().max(1) as f32;
        (0..samples)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                freqs
                    .iter()
                    .map(|&f| (2.0 * std::f32::consts::PI * f * t).sin())
                    .sum::<f32>()
                    * scale
            })
            .collect()
    }

    #[test]
    fn sliding_window_segments_18s_two_speaker_alternating_clip_into_a_and_b() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetMemorySettings {},
            })
            .unwrap()
        else { panic!() };
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        })
        .unwrap();
        let kb = root.kb_store_for_test();

        // 18s clip: A(4.5s) -> B(4.5s) -> A(4.5s) -> B(4.5s)
        let seg_len = 16_000 * 9 / 2;
        let voice_a = synth_voice(&[115.0, 230.0, 345.0], seg_len);
        let voice_b = synth_voice(&[1400.0, 2100.0, 3100.0], seg_len);
        let desc_a = acoustic_voice_descriptor(&voice_a).unwrap();
        let desc_b = acoustic_voice_descriptor(&voice_b).unwrap();
        assert!(
            cosine_similarity(&desc_a, &desc_b) < CLUSTER_COSINE_THRESHOLD,
            "distinct synthetic voices must fall below 0.72 cosine threshold"
        );
        let mut clip = Vec::with_capacity(seg_len * 4);
        clip.extend_from_slice(&voice_a);
        clip.extend_from_slice(&voice_b);
        clip.extend_from_slice(&voice_a);
        clip.extend_from_slice(&voice_b);
        assert_eq!(clip.len(), 16_000 * 18);

        let spans = segment_sliding_window_speakers(&kb, "20261219-18s", &clip, 5000, acoustic_voice_descriptor);
        let distinct: std::collections::BTreeSet<&str> =
            spans.iter().map(|s| s.cluster_label.as_str()).collect();
        assert!(distinct.contains("说话人 A"), "missing 说话人 A in {spans:?}");
        assert!(distinct.contains("说话人 B"), "missing 说话人 B in {spans:?}");
        assert_eq!(distinct.len(), 2, "expected exactly 2 speaker clusters, got {spans:?}");
        assert!(spans.len() >= 3, "expected alternating speaker turns, got {spans:?}");
        assert_eq!(spans[0].cluster_label, "说话人 A");
        assert_eq!(spans[1].cluster_label, "说话人 B");
    }

    #[test]
    fn remote_meeting_track_16s_two_speaker_clusters_distinct_remote_speakers_and_supports_voiceprint_and_claim() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetMemorySettings {},
            })
            .unwrap()
        else { panic!() };
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        })
        .unwrap();
        let kb = root.kb_store_for_test();
        let sv = root.speaker_voice_for_test();

        // Synthetic 16s remote loopback meeting clip: 4s A -> 4s B -> 4s A -> 4s B
        let seg_len = 16_000 * 4;
        let voice_a = synth_voice(&[115.0, 230.0, 345.0], seg_len);
        let voice_b = synth_voice(&[1400.0, 2100.0, 3100.0], seg_len);
        let mut clip = Vec::with_capacity(seg_len * 4);
        clip.extend_from_slice(&voice_a);
        clip.extend_from_slice(&voice_b);
        clip.extend_from_slice(&voice_a);
        clip.extend_from_slice(&voice_b);
        assert_eq!(clip.len(), 16_000 * 16);

        let now_ts = crate::desktop_root::now();
        let src_ref = memoweave_domain::SourceRef {
            device_id: memoweave_domain::DeviceId::new(),
            stream_id: memoweave_domain::StreamId::new(),
            sequence: 1,
        };
        let rev = memoweave_domain::RevisionRef {
            entity_id: memoweave_domain::EntityId::new(),
            revision_id: memoweave_domain::RevisionId::new(),
            number: 1,
        };
        let record = memoweave_ingestion::SourceRecord {
            schema_version: 1,
            source: src_ref.clone(),
            revision: rev.clone(),
            kind: memoweave_domain::SourceKind::SystemAudio,
            display_name: "会议远端 · 腾讯会议".into(),
            mime_type: "audio/wav".into(),
            content_sha256: "a".repeat(64),
            content_bytes: (clip.len() * 2) as u64,
            resource: memoweave_policy::Resource {
                channel: memoweave_policy::Channel::SystemAudio,
                id: "wac-remote-test".into(),
            },
            use_scope: memoweave_policy::UseScope::LongTerm,
            epochs: memoweave_domain::Epochs { policy: 1, deletion: 0 },
            time: memoweave_domain::TemporalContext {
                occurred: memoweave_domain::OccurrenceTime::Known { at: now_ts.clone() },
                captured_at: now_ts.clone(),
                received_at: now_ts.clone(),
                recorded_at: now_ts,
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: memoweave_ingestion::ImportPurpose::Background,
            availability: memoweave_ingestion::SourceAvailability {
                raw: memoweave_ingestion::Availability::Available,
                transcript: memoweave_ingestion::Availability::Available,
                excerpt: memoweave_ingestion::Availability::Available,
                image: memoweave_ingestion::Availability::Unavailable {
                    reason: memoweave_ingestion::UnavailableReason::NotCollected,
                },
            },
            processing: memoweave_ingestion::ProcessingState::Parsed,
            lifecycle: memoweave_ingestion::SourceLifecycle::Active,
        };
        let view = memoweave_ingestion::RepresentationView {
            source: src_ref.clone(),
            revision: rev,
            units: vec![memoweave_ingestion::ParsedUnit {
                unit: memoweave_ingestion::DocumentUnit::TranscriptSegment { segment_zero_based: 0 },
                text: "两位远端同事轮流同步了项目排期与测试风险。".into(),
                audio_range: None,
            }],
            gaps: vec![],
            audio_layout: None,
            image_layout: None,
            extensions: vec![memoweave_ingestion::RepresentationExtension {
                namespace: "WAC.capture".into(),
                schema_version: 1,
                artifact: memoweave_ingestion::TextArtifact::Transcript,
                payload: serde_json::json!({
                    "metadata": { "track_role": "remote", "meeting_app": "腾讯会议" }
                }),
                dependencies: vec![],
            }],
        };

        sv.cluster_captured_segments(&record, &view, &clip);
        let src_key = src_ref.idempotency_key();
        let segs = kb.list_speaker_segments_for_source(&src_key).unwrap();
        let labels: std::collections::BTreeSet<&str> =
            segs.iter().map(|s| s.cluster_label.as_str()).collect();
        assert!(labels.contains("远端 · 说话人 A"), "missing 远端 · 说话人 A in {segs:?}");
        assert!(labels.contains("远端 · 说话人 B"), "missing 远端 · 说话人 B in {segs:?}");
        assert!(segs.iter().all(|s| s.speaker_cluster_id.starts_with("remote-spk-")));
        assert!(segs.iter().all(|s| s.track_role.as_deref() == Some("remote")));
        assert!(segs.iter().all(|s| s.meeting_app.as_deref() == Some("腾讯会议")));

        let track_ctx = AudioTrackContext {
            track_role: Some("remote".into()),
            meeting_app: Some("腾讯会议".into()),
        };
        let r0 = resolve_unit_speaker(Some(kb.as_ref()), &src_key, 0, true, None, false, &track_ctx);
        assert_eq!(r0.speaker_label.as_deref(), Some("远端 · 说话人 A"));
        assert_eq!(r0.track_role.as_deref(), Some("remote"));
        let r1 = resolve_unit_speaker(Some(kb.as_ref()), &src_key, 1, true, None, false, &track_ctx);
        assert_eq!(r1.speaker_label.as_deref(), Some("远端 · 说话人 B"));
        assert_ne!(r0.speaker_cluster_id, r1.speaker_cluster_id);

        // Voiceprint match formats as "远端 · <匹配姓名>" on remote track.
        let r_vp = resolve_unit_speaker(Some(kb.as_ref()), &src_key, 0, true, Some("林知微"), true, &track_ctx);
        assert_eq!(r_vp.speaker_label.as_deref(), Some("远端 · 林知微"));
        assert_eq!(r_vp.speaker_claimed, Some(true));

        // Claiming a remote-spk cluster persists cleanly via claim_audio_speaker.
        let DesktopView::AudioSpeakerClaimed { speaker_label, .. } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::ClaimAudioSpeaker {
                    source_id: src_key.clone(),
                    unit_index: Some(0),
                    speaker_cluster_id: r0.speaker_cluster_id.clone(),
                    person_name: "林知微".into(),
                    person_id: None,
                    enroll_voiceprint: Some(false),
                },
            })
            .unwrap()
        else { panic!() };
        assert_eq!(speaker_label, "林知微");
        let after = resolve_unit_speaker(Some(kb.as_ref()), &src_key, 0, true, None, false, &track_ctx);
        assert_eq!(after.speaker_label.as_deref(), Some("林知微"));
        assert_eq!(after.speaker_claimed, Some(true));
    }
}
