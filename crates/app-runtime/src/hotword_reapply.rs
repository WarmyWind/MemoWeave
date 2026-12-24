//! Track 22C: Inline audio transcript unit editing & batch retroactive hotword re-apply.
use super::*;
use crate::kb_store::now_ms;
use memoweave_desktop::{DesktopView, UiError, error};
use memoweave_domain::{Epochs, SourceKind, SourceRef};
use memoweave_ingestion::{RepresentationView, SourceRecord};
use memoweave_policy::{Stage, UseScope};
use std::collections::BTreeSet;

const MAX_UNIT_TEXT_CHARS: usize = 4_000;

fn is_audio_kind(kind: &SourceKind) -> bool {
    matches!(
        kind,
        SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
    )
}

fn preferred_hotword_namespace(view: &RepresentationView) -> &'static str {
    for ns in ["WAC.capture", "SYN.capture", "IMP.speech"] {
        if view.extensions.iter().any(|e| e.namespace == ns) {
            return ns;
        }
    }
    "WAC.capture"
}

impl DesktopRoot {
    fn republish_audio_view(
        &self,
        record: &SourceRecord,
        view: &mut RepresentationView,
        epochs: Epochs,
    ) -> Result<SourceRecord, UiError> {
        let profile = self.profile.clone();
        let controls = self.controls.clone();
        let check_epochs = epochs.clone();
        let live: crate::work_registry::WorkGate = Arc::new(move || {
            !controls.blocked()
                && profile.memory_allowed(Stage::Persist)
                && profile
                    .policy()
                    .cache_stamp()
                    .is_ok_and(|s| s.epochs == check_epochs)
        });
        let updated = self
            .capture_admission
            .with_record(record, live.clone(), || {
                let partial = !view.gaps.is_empty();
                let published = self
                    .modules
                    .sources
                    .publish_representation_checked(
                        &record.source,
                        &record.revision,
                        view.clone(),
                        partial,
                        |_| live(),
                    )
                    .map_err(|_| unavailable())?;
                view.revision = published.revision.clone();
                self.index_authority
                    .index(
                        &self.modules.lexical,
                        &published,
                        view,
                        epochs.clone(),
                        live.clone(),
                    )
                    .map_err(|_| unavailable())?;
                Ok(published)
            })?;
        self.refresh_timeline_for_source(&updated.source, view);
        self.semantic.schedule_auto_sync();
        let _ = self.context_builder.invalidate();
        Ok(updated)
    }

    fn refresh_timeline_for_source(&self, source: &SourceRef, updated_view: &RepresentationView) {
        let Ok(entries) = self.kb.list_timeline_entries(false) else {
            return;
        };
        let target_key = source.idempotency_key();
        let ts = now_ms();
        for mut entry in entries {
            let refs = entry.all_source_refs();
            if !refs.iter().any(|r| r.idempotency_key() == target_key) {
                continue;
            }
            let mut parts = Vec::new();
            for sr in &refs {
                if sr.idempotency_key() == target_key {
                    for u in &updated_view.units {
                        let t = u.text.trim();
                        if !t.is_empty() {
                            parts.push(t.to_owned());
                        }
                    }
                } else if let Ok(v) = self.modules.sources.view(sr, &UseScope::LongTerm) {
                    for u in &v.units {
                        let t = u.text.trim();
                        if !t.is_empty() {
                            parts.push(t.to_owned());
                        }
                    }
                }
            }
            let joined: String = parts.join(" ").chars().take(4_000).collect();
            if !joined.is_empty() && joined != entry.body {
                entry.body = joined;
                entry.updated_ms = ts;
                let _ = self.kb.upsert_timeline_entry(&entry);
            }
        }
    }

    pub(super) fn update_audio_transcript_unit_impl(
        &self,
        source_id: &str,
        unit_index: u32,
        text: &str,
    ) -> Result<DesktopView, UiError> {
        let clean = text.trim();
        if clean.is_empty() || clean.chars().count() > MAX_UNIT_TEXT_CHARS {
            return Err(error(
                "invalid_transcript_text",
                "转写文本不能为空且不可超过 4000 字。",
            ));
        }
        if !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(error("memory_disabled", "请先开启本机工作记忆。"));
        }
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let source_ref = speaker_claim_ops::parse_source_key(source_id)
            .ok_or_else(|| error("invalid_source_id", "无效的音频来源标识。"))?;
        let record = self
            .modules
            .sources
            .current(&source_ref, &UseScope::LongTerm)
            .map_err(|_| error("source_not_found", "未找到对应的音频记录。"))?;
        if !is_audio_kind(&record.kind) {
            return Err(error("not_audio_source", "仅支持编辑音频转写片段。"));
        }
        let mut view = self
            .modules
            .sources
            .view(&source_ref, &UseScope::LongTerm)
            .map_err(|_| error("transcript_not_found", "该音频尚未生成可编辑转写。"))?;
        let idx = unit_index as usize;
        let Some(unit) = view.units.get(idx) else {
            return Err(error("invalid_unit_index", "未找到对应的转写片段序号。"));
        };
        let old_text = unit.text.clone();
        if old_text == clean {
            return Ok(DesktopView::AudioTranscriptUnitUpdated {
                source_id: record.source.idempotency_key(),
                source_revision: record.revision.revision_id.to_string(),
                unit_index,
                text: clean.to_owned(),
                suggestions_added: 0,
            });
        }
        let raw_units: Vec<String> = view.units.iter().map(|u| u.text.clone()).collect();
        let ns = preferred_hotword_namespace(&view);
        crate::hotword_corrector::ensure_raw_asr_text_metadata(&mut view, ns, &raw_units);
        view.units[idx].text = clean.to_owned();
        let updated = self.republish_audio_view(&record, &mut view, stamp.epochs)?;
        let existing_hw = self.perception.hotwords();
        let cands = crate::hotword_corrector::extract_edit_hotword_candidates(
            &old_text,
            clean,
            &existing_hw,
        );
        let suggestions_added = self
            .kb
            .enqueue_hotword_suggestions(&cands, Some(&updated.display_name))
            .unwrap_or(0) as u32;
        Ok(DesktopView::AudioTranscriptUnitUpdated {
            source_id: updated.source.idempotency_key(),
            source_revision: updated.revision.revision_id.to_string(),
            unit_index,
            text: clean.to_owned(),
            suggestions_added,
        })
    }

    pub(super) fn reapply_hotwords_recent_impl(
        &self,
        days: Option<u32>,
    ) -> Result<DesktopView, UiError> {
        if !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(error("memory_disabled", "请先开启本机工作记忆。"));
        }
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let window_days = days.unwrap_or(7).clamp(1, 90);
        let since_ms = now_ms().saturating_sub(i64::from(window_days) * 86_400_000);
        let hw_cfg = crate::perception_coalescer::build_runtime_hotword_config(
            Some(&self.perception),
            Some(&self.perception_coalescer),
        );
        let mut seen = BTreeSet::new();
        let mut candidates = Vec::new();
        if let Ok(recent) =
            self.modules
                .sources
                .list_recent_audio_sources(since_ms, &UseScope::LongTerm, 500)
        {
            for sr in recent {
                if seen.insert(sr.idempotency_key()) {
                    candidates.push(sr);
                }
            }
        }
        if let Ok(entries) = self.kb.list_timeline_entries(false) {
            for entry in entries {
                if entry.occurred_ms < since_ms {
                    continue;
                }
                for sr in entry.all_source_refs() {
                    if seen.insert(sr.idempotency_key()) {
                        candidates.push(sr);
                    }
                }
            }
        }
        let mut scanned_sources = 0u32;
        let mut updated_sources = 0u32;
        let mut total_replacements = 0u32;
        for sr in candidates {
            let Ok(record) = self.modules.sources.current(&sr, &UseScope::LongTerm) else {
                continue;
            };
            if !is_audio_kind(&record.kind) {
                continue;
            }
            let Ok(mut view) = self.modules.sources.view(&sr, &UseScope::LongTerm) else {
                continue;
            };
            scanned_sources = scanned_sources.saturating_add(1);
            let ns = preferred_hotword_namespace(&view);
            let count = crate::hotword_corrector::reapply_to_representation_view(
                &mut view, ns, &hw_cfg,
            );
            if count == 0 {
                continue;
            }
            if self
                .republish_audio_view(&record, &mut view, stamp.epochs.clone())
                .is_ok()
            {
                updated_sources = updated_sources.saturating_add(1);
                total_replacements = total_replacements.saturating_add(count as u32);
            }
        }
        let summary = if updated_sources == 0 {
            format!("已扫描近 {window_days} 天内 {scanned_sources} 条录音，未发现需要更新的热词纠偏。")
        } else {
            format!(
                "已扫描近 {window_days} 天内 {scanned_sources} 条录音，更新 {updated_sources} 条记录（共 {total_replacements} 处热词纠偏并重建检索索引）。"
            )
        };
        Ok(DesktopView::HotwordsReapplied {
            scanned_sources,
            updated_sources,
            total_replacements,
            summary,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_lifecycle::retention::{RetentionClass, RetentionRegistration};
    use memoweave_retrieval::fulltext::FulltextQuery;
    use sha2::{Digest, Sha256};

    fn enable_memory(root: &DesktopRoot) {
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
    }

    fn seed_audio_source(root: &DesktopRoot, seq: u64, text: &str) -> SourceRecord {
        let mic_res = Resource {
            channel: Channel::Microphone,
            id: format!("hw-test-mic-{seq}"),
        };
        {
            let snap = root.profile.policy().snapshot().unwrap();
            let mut grants = snap.grants;
            grants.push(Grant {
                id: GrantId::new(),
                permission: Permission::Memory,
                resources: BTreeSet::from([mic_res.clone()]),
                purposes: BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::new(),
                expires_at: None,
                revoked: false,
            });
            root.profile
                .policy()
                .replace_grants(snap.epochs.policy, grants, "test-grant-mic-hw")
                .unwrap();
        }
        let raw = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x80\x3e\x00\x00\x00\x7d\x00\x00\x02\x00\x10\x00data\x00\x00\x00\x00";
        let sha = format!("{:x}", Sha256::digest(raw));
        let ts = now();
        let stamp = root.profile.policy().cache_stamp().unwrap();
        let src_ref = SourceRef {
            device_id: root.profile.identity().device,
            stream_id: StreamId::new(),
            sequence: seq,
        };
        let rev = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        let record = SourceRecord {
            schema_version: 1,
            source: src_ref.clone(),
            revision: rev.clone(),
            kind: SourceKind::Microphone,
            resource: mic_res,
            display_name: format!("语音记录 #{seq}"),
            mime_type: "audio/wav".into(),
            content_sha256: sha,
            content_bytes: raw.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: ts.clone() },
                captured_at: ts.clone(),
                received_at: ts.clone(),
                recorded_at: ts,
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: Availability::Available,
                transcript: Availability::Available,
                excerpt: Availability::Available,
                image: Availability::Unavailable { reason: UnavailableReason::NotCollected },
            },
            processing: ProcessingState::Parsed,
            lifecycle: SourceLifecycle::Active,
            epochs: stamp.epochs.clone(),
        };
        let view = RepresentationView {
            source: src_ref.clone(),
            revision: rev,
            units: vec![ParsedUnit {
                unit: DocumentUnit::TranscriptSegment { segment_zero_based: 0 },
                text: text.into(),
                audio_range: None,
            }],
            gaps: vec![],
            audio_layout: Some(AudioLayout {
                samples_per_channel: 16_000,
                sample_rate: 16_000,
                channels: 1,
            }),
            image_layout: None,
            extensions: vec![RepresentationExtension {
                namespace: "WAC.capture".into(),
                schema_version: 1,
                artifact: TextArtifact::Transcript,
                payload: serde_json::json!({ "metadata": {} }),
                dependencies: vec![],
            }],
        };
        let live: crate::work_registry::WorkGate = Arc::new(|| true);
        root.capture_admission
            .with_record(&record, live.clone(), || {
                let anchor = record.time.captured_at.utc.timestamp_millis();
                root.profile
                    .retention()
                    .register_batch(
                        vec![
                            RetentionRegistration {
                                key: text_retention_key(&record.source),
                                owner: "ING".into(),
                                class: RetentionClass::WorkText,
                                anchor_ms: anchor,
                                explicit_until_ms: None,
                                sources: vec![record.source.clone()],
                                derived_keys: vec![],
                            },
                            RetentionRegistration {
                                key: binary_retention_key(&record.source),
                                owner: "ING".into(),
                                class: RetentionClass::OriginalAudio,
                                anchor_ms: anchor,
                                explicit_until_ms: None,
                                sources: vec![record.source.clone()],
                                derived_keys: vec![],
                            },
                        ],
                        stamp.epochs.clone(),
                    )
                    .map_err(|_| unavailable())?;
                let acc = root
                    .modules
                    .sources
                    .accept(record.clone(), raw)
                    .map_err(|_| unavailable())?;
                let mut v = view.clone();
                v.revision = acc.revision.clone();
                let pub_rec = root
                    .modules
                    .sources
                    .publish_representation_checked(&acc.source, &acc.revision, v.clone(), false, |_| true)
                    .map_err(|_| unavailable())?;
                v.revision = pub_rec.revision.clone();
                root.index_authority
                    .index(&root.modules.lexical, &pub_rec, &v, stamp.epochs.clone(), live.clone())
                    .map_err(|_| unavailable())?;
                Ok(pub_rec)
            })
            .unwrap()
    }

    fn fts_hits(root: &DesktopRoot, term: &str) -> usize {
        let stamp = root.profile.policy().cache_stamp().unwrap();
        let q = FulltextQuery {
            query: memoweave_retrieval::QuerySpec {
                schema_version: 1,
                query_id: RunId::new(),
                revision: 1,
                text: term.into(),
                event_refs: vec![],
                project_hint: None,
                period: None,
                known_at: None,
                use_scope: UseScope::LongTerm,
            },
            processing_epochs: stamp.epochs,
            limit: 10,
        };
        root.modules.lexical.search(&q).map(|r| r.hits.len()).unwrap_or(0)
    }

    #[test]
    fn inline_unit_edit_publishes_new_revision_reindexes_fts_and_queues_hotword_suggestion() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        enable_memory(&root);
        let rec = seed_audio_source(&root, 1, "请林芝威负责本次星桥方案评审");
        let old_rev = rec.revision.revision_id.to_string();
        assert_eq!(fts_hits(&root, "林知微"), 0);

        let DesktopView::AudioTranscriptUnitUpdated {
            source_id,
            source_revision,
            unit_index,
            text,
            suggestions_added,
        } = root
            .update_audio_transcript_unit_impl(
                &rec.source.idempotency_key(),
                0,
                "请林知微负责本次星桥方案评审",
            )
            .unwrap()
        else { panic!() };
        assert_eq!(source_id, rec.source.idempotency_key());
        assert_ne!(source_revision, old_rev);
        assert_eq!(unit_index, 0);
        assert_eq!(text, "请林知微负责本次星桥方案评审");
        assert!(suggestions_added >= 1, "expected hotword suggestion from edit");

        let view = root.modules.sources.view(&rec.source, &UseScope::LongTerm).unwrap();
        assert_eq!(view.units[0].text, "请林知微负责本次星桥方案评审");
        let (raw_asr, _) = crate::hotword_corrector::extract_hotword_provenance(Some(&view));
        assert_eq!(raw_asr.as_deref(), Some("请林芝威负责本次星桥方案评审"));
        assert!(fts_hits(&root, "林知微") >= 1, "FTS5 must index edited unit text");
        let pending = root.kb.list_pending_hotword_suggestions().unwrap();
        assert!(pending.iter().any(|s| s.term == "林知微"), "queued suggestions: {pending:?}");
    }

    #[test]
    fn reapply_hotwords_recent_retroactively_fixes_recorded_audio_and_reindexes_fts() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        enable_memory(&root);
        let rec1 = seed_audio_source(&root, 10, "今天同步了织季桌面端的语音热词");
        let rec2 = seed_audio_source(&root, 11, "无关日常备忘录不需要改写");
        let rev1_before = rec1.revision.revision_id.to_string();
        let rev2_before = rec2.revision.revision_id.to_string();

        root.perception.add_hotword_entry("织季 => 织记").unwrap();
        assert_eq!(fts_hits(&root, "织记"), 0);

        let DesktopView::HotwordsReapplied {
            scanned_sources,
            updated_sources,
            total_replacements,
            summary,
        } = root.reapply_hotwords_recent_impl(Some(7)).unwrap()
        else { panic!() };
        assert_eq!(scanned_sources, 2);
        assert_eq!(updated_sources, 1);
        assert_eq!(total_replacements, 1);
        assert!(summary.contains("更新 1 条记录"));

        let r1_after = root.modules.sources.current(&rec1.source, &UseScope::LongTerm).unwrap();
        let r2_after = root.modules.sources.current(&rec2.source, &UseScope::LongTerm).unwrap();
        assert_ne!(r1_after.revision.revision_id.to_string(), rev1_before);
        assert_eq!(r2_after.revision.revision_id.to_string(), rev2_before, "unchanged clip must not be republished");
        let v1 = root.modules.sources.view(&rec1.source, &UseScope::LongTerm).unwrap();
        assert_eq!(v1.units[0].text, "今天同步了织记桌面端的语音热词");
        assert!(fts_hits(&root, "织记") >= 1, "reapplied audio must be indexed in FTS5");
    }
}
