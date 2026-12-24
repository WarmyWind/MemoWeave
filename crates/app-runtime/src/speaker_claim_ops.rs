//! 1-Click Audio Speaker Claim + Edit-Derived Hotword Suggestion operations on DesktopRoot.
use super::*;
use crate::{
    event_details::stable_id,
    kb_perception_store::StoredSpeakerClaim,
    kb_store::now_ms,
};
use memoweave_desktop::{DesktopView, HotwordSuggestion, UiError, error};
use memoweave_domain::{DeviceId, EntityId, SourceRef, StreamId};
use memoweave_policy::{Stage, UseScope};

pub(crate) fn parse_source_key(raw: &str) -> Option<SourceRef> {
    let trimmed = raw.trim().strip_prefix("source:").unwrap_or(raw.trim());
    let mut parts = trimmed.split(':');
    let dev = uuid::Uuid::parse_str(parts.next()?).ok()?;
    let strm = uuid::Uuid::parse_str(parts.next()?).ok()?;
    let seq: u64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SourceRef {
        device_id: DeviceId::try_from(dev).ok()?,
        stream_id: StreamId::try_from(strm).ok()?,
        sequence: seq,
    })
}

impl DesktopRoot {
    pub(crate) fn enqueue_edit_hotword_suggestions(
        &self,
        before_title: &str,
        after_title: &str,
        before_body: &str,
        after_body: &str,
        source_title: Option<&str>,
    ) {
        let existing = self.perception.hotwords();
        let mut cands = crate::hotword_corrector::extract_edit_hotword_candidates(
            before_title,
            after_title,
            &existing,
        );
        if cands.len() < 3 {
            let body_cands = crate::hotword_corrector::extract_edit_hotword_candidates(
                before_body,
                after_body,
                &existing,
            );
            for c in body_cands {
                if !cands.iter().any(|x| x.entry.eq_ignore_ascii_case(&c.entry)) {
                    cands.push(c);
                    if cands.len() >= 3 {
                        break;
                    }
                }
            }
        }
        if !cands.is_empty() {
            let _ = self.kb.enqueue_hotword_suggestions(&cands, source_title);
        }
    }

    pub(crate) fn list_hotword_suggestions_impl(&self) -> Result<Vec<HotwordSuggestion>, UiError> {
        self.kb.list_pending_hotword_suggestions()
    }

    pub(crate) fn accept_hotword_suggestion_impl(
        &self,
        id: &str,
    ) -> Result<DesktopView, UiError> {
        let mut sug = self
            .kb
            .get_hotword_suggestion(id.trim())?
            .ok_or_else(|| error("not_found", "未找到该热词建议。"))?;
        let policy = self.perception.add_hotword_entry(&sug.entry)?;
        self.kb.set_hotword_suggestion_status(&sug.id, "accepted")?;
        sug.status = "accepted".into();
        let pending_count = self.kb.list_pending_hotword_suggestions()?.len() as u32;
        self.perception_watcher.wake();
        self.notify_control_state_changed();
        Ok(DesktopView::HotwordSuggestionUpdated {
            suggestion: sug,
            policy,
            pending_count,
        })
    }

    pub(crate) fn dismiss_hotword_suggestion_impl(
        &self,
        id: &str,
    ) -> Result<DesktopView, UiError> {
        let mut sug = self
            .kb
            .get_hotword_suggestion(id.trim())?
            .ok_or_else(|| error("not_found", "未找到该热词建议。"))?;
        self.kb.set_hotword_suggestion_status(&sug.id, "dismissed")?;
        sug.status = "dismissed".into();
        let pending_count = self.kb.list_pending_hotword_suggestions()?.len() as u32;
        Ok(DesktopView::HotwordSuggestionUpdated {
            suggestion: sug,
            policy: self.perception.policy(),
            pending_count,
        })
    }
}

impl DesktopRoot {
    fn ensure_claimed_person_id(
        &self,
        clean_name: &str,
        explicit_person_id: Option<&str>,
    ) -> Result<(String, Option<EntityId>), UiError> {
        if let Some(pid) = explicit_person_id.map(str::trim).filter(|s| !s.is_empty()) {
            let entity_id = crate::desktop_root::people::parse_entity_node_id(pid);
            return Ok((pid.to_owned(), entity_id));
        }
        if let Ok(found) = self.modules.memory.find_entities(clean_name, None)
            && let Some(existing) = found.into_iter().find(|e| {
                e.entity.kind == memoweave_memory::EntityKind::Person
                    && e.entity.redirected_to.is_none()
                    && e.entity.name == clean_name
            })
        {
            return Ok((format!("entity:{}", existing.entity.id), Some(existing.entity.id)));
        }
        if let Ok(nodes) = self.kb.list_nodes(false)
            && let Some(node) = nodes
                .into_iter()
                .find(|n| n.kind == "person" && !n.deleted && n.title.trim() == clean_name)
        {
            let entity_id = crate::desktop_root::people::parse_entity_node_id(&node.id);
            return Ok((node.id, entity_id));
        }
        if let Ok(DesktopView::PersonConfirmed { person, .. }) =
            self.confirm_person_candidate(clean_name, None, None, &[], None)
        {
            return Ok((format!("entity:{person}"), Some(person)));
        }
        let fallback_id = crate::desktop_root::people::stable_unconfirmed_person_id(clean_name, None);
        let ts = now_ms();
        let _ = self.kb.upsert_node(&crate::kb_store::StoredKbNode {
            id: fallback_id.clone(),
            kind: "person".into(),
            title: clean_name.to_owned(),
            summary: String::new(),
            tags: vec!["发言人认领".into()],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        });
        Ok((fallback_id, None))
    }

    pub(crate) fn claim_audio_speaker_impl(
        &self,
        source_id: &str,
        unit_index: Option<u32>,
        speaker_cluster_id: Option<&str>,
        person_name: &str,
        person_id: Option<&str>,
        enroll_voiceprint: Option<bool>,
    ) -> Result<DesktopView, UiError> {
        if !self.profile.memory_allowed(Stage::Persist) {
            return Err(error("memory_disabled", "请先开启本机工作记忆后再认领发言人。"));
        }
        let clean_source = source_id.trim().strip_prefix("source:").unwrap_or(source_id.trim());
        let clean_name = person_name.trim();
        let (resolved_person_id, entity_opt) = self.ensure_claimed_person_id(clean_name, person_id)?;
        let ts = now_ms();
        let segments = self.kb.list_speaker_segments_for_source(clean_source)?;
        let derived_cluster = speaker_cluster_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                unit_index
                    .and_then(|idx| segments.iter().find(|s| s.unit_index == idx))
                    .map(|s| s.speaker_cluster_id.clone())
            });
        let parsed_src = parse_source_key(clean_source);
        let enrolled_voiceprint = if enroll_voiceprint == Some(true)
            && let (Some(sr), Some(eid)) = (&parsed_src, entity_opt)
        {
            self.speaker_voice
                .enroll_claim_voiceprint_best_effort(sr, unit_index, eid)
        } else {
            false
        };
        let mut updated_units = 0u32;
        if let Some(cid) = &derived_cluster {
            self.kb.upsert_speaker_claim(&StoredSpeakerClaim {
                claim_key: format!("cluster:{cid}"),
                source_id: clean_source.to_owned(),
                unit_index,
                speaker_cluster_id: Some(cid.clone()),
                person_name: clean_name.to_owned(),
                person_id: resolved_person_id.clone(),
                enrolled_voiceprint,
                updated_ms: ts,
            })?;
            updated_units = updated_units.max(self.kb.count_speaker_segments_for_cluster(cid)?);
        }
        if let Some(idx) = unit_index {
            self.kb.upsert_speaker_claim(&StoredSpeakerClaim {
                claim_key: format!("unit:{clean_source}:{idx}"),
                source_id: clean_source.to_owned(),
                unit_index: Some(idx),
                speaker_cluster_id: derived_cluster.clone(),
                person_name: clean_name.to_owned(),
                person_id: resolved_person_id.clone(),
                enrolled_voiceprint,
                updated_ms: ts,
            })?;
            updated_units = updated_units.max(1);
        } else if derived_cluster.is_none() {
            self.kb.upsert_speaker_claim(&StoredSpeakerClaim {
                claim_key: format!("source:{clean_source}"),
                source_id: clean_source.to_owned(),
                unit_index: None,
                speaker_cluster_id: None,
                person_name: clean_name.to_owned(),
                person_id: resolved_person_id.clone(),
                enrolled_voiceprint,
                updated_ms: ts,
            })?;
            let view_units = parsed_src
                .as_ref()
                .and_then(|sr| self.modules.sources.view(sr, &UseScope::LongTerm).ok())
                .map(|v| v.units.len() as u32)
                .unwrap_or(1);
            updated_units = view_units.max(1);
        }
        // Link claimed person into matching timeline entries so timeline facets reflect the claim immediately.
        if let Ok(entries) = self.kb.list_timeline_entries(false) {
            for mut entry in entries {
                let matches_src = entry
                    .all_source_refs()
                    .iter()
                    .any(|sr| sr.idempotency_key() == clean_source);
                if matches_src && !entry.person_ids.iter().any(|p| p == &resolved_person_id) {
                    entry.person_ids.push(resolved_person_id.clone());
                    entry.updated_ms = ts;
                    let _ = self.kb.upsert_timeline_entry(&entry);
                }
            }
        }
        let _ = stable_id(&("claim-ack", clean_source, &resolved_person_id));
        Ok(DesktopView::AudioSpeakerClaimed {
            source_id: clean_source.to_owned(),
            updated_units: updated_units.max(1),
            speaker_label: clean_name.to_owned(),
            person_id: resolved_person_id,
            enrolled_voiceprint,
        })
    }
}
