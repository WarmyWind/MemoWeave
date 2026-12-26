//! Keyframe visual inspection, saved chat sessions, and confirmed person metadata.
use super::*;

impl DesktopRoot {
    pub fn analyze_image(
        &self,
        image_path: &Path,
        prompt: &str,
        max_tokens: Option<u32>,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<memoweave_agent_host::pi_process::AnalyzeImageResult, memoweave_agent_host::pi_process::AnalyzeImageError> {
        self.llm.analyze_image(image_path, prompt, max_tokens, cancel)
    }
    pub(super) fn attach_visual_to_detail(&self, detail: &mut EventDetail) {
        if let Ok(Some(v)) = self.perception.get_event_visual(&detail.id.to_string()) {
            detail.keyframe_path = v.keyframe_rel;
            detail.visual_summary = v.visual_summary;
            detail.visual_status = Some(v.visual_status);
            detail.visual_model = v.visual_model;
        }
    }
    pub(super) fn prune_deleted_keyframes(&self) {
        let Ok(visuals) = self.perception.list_event_visuals() else {
            return;
        };
        let Ok(entries) = self.kb.list_timeline_entries(true) else {
            return;
        };
        let map: std::collections::BTreeMap<String, _> = entries
            .into_iter()
            .map(|e| (e.id.to_string(), e))
            .collect();
        for event_id in visuals.keys() {
            let remove = match map.get(event_id) {
                Some(entry) if entry.deleted => true,
                Some(entry) => {
                    let refs = entry.all_source_refs();
                    !refs.is_empty()
                        && refs
                            .iter()
                            .all(|sr| self.modules.sources.current(sr, &UseScope::LongTerm).is_err())
                }
                None => false,
            };
            if remove {
                self.perception.delete_event_visual(event_id);
            }
        }
    }
    pub(super) fn read_event_keyframe_impl(&self, event_id: EntityId) -> Result<EventKeyframeData, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error("memory_disabled", "请先开启本机工作记忆。"));
        }
        if let Ok(Some(entry)) = self.kb.get_timeline_entry(event_id)
            && entry.deleted
        {
            return Err(error("keyframe_unavailable", "该记录已删除，无法查看关键帧。"));
        }
        self.perception.read_event_keyframe(event_id)
    }
    pub(super) fn analyze_event_image_now_impl(
        &self,
        event_id: EntityId,
    ) -> Result<EventImageAnalysisResult, UiError> {
        if !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(error("memory_disabled", "请先开启本机工作记忆。"));
        }
        if let Ok(Some(entry)) = self.kb.get_timeline_entry(event_id)
            && entry.deleted
        {
            return Err(error("keyframe_unavailable", "该记录已删除，无法分析关键帧。"));
        }
        let (abs, _, _, rec) = self.perception.resolve_event_keyframe(event_id)?;
        let policy = self.perception.policy();
        let label = rec.window_label.as_deref().unwrap_or("");
        if crate::perception_policy::is_window_denied(&policy, "", label) {
            return Err(error("window_denied", "该关键帧属于受保护隐私窗口，已拒绝分析。"));
        }
        if !self.llm.vision_ready() {
            let _ = self.perception.upsert_event_visual(
                &crate::perception_policy::EventVisualRecord {
                    event_id: event_id.to_string(),
                    keyframe_rel: rec.keyframe_rel,
                    visual_summary: rec.visual_summary,
                    visual_model: rec.visual_model,
                    visual_status: "skipped_no_vision".into(),
                    window_label: rec.window_label,
                    updated_ms: chrono::Utc::now().timestamp_millis(),
                },
            );
            return Ok(EventImageAnalysisResult {
                event_id,
                visual_status: "skipped_no_vision".into(),
                visual_summary: None,
                visual_model: None,
            });
        }
        let cancel = self.controls.signal.clone();
        let (status, summary, model) = match self.llm.analyze_image(
            &abs,
            crate::perception_policy::VISION_ANALYSIS_PROMPT,
            Some(crate::perception_policy::VISION_ANALYSIS_MAX_TOKENS),
            &cancel,
        ) {
            Ok(res) => {
                self.perception_coalescer
                    .append_visual_summary(event_id, &res.text);
                ("done", Some(res.text), Some(res.model_id))
            }
            Err(memoweave_agent_host::pi_process::AnalyzeImageError::Unsupported) => {
                ("skipped_no_vision", None, None)
            }
            Err(_) => ("failed", None, None),
        };
        let _ = self.perception.upsert_event_visual(
            &crate::perception_policy::EventVisualRecord {
                event_id: event_id.to_string(),
                keyframe_rel: rec.keyframe_rel,
                visual_summary: summary.clone(),
                visual_model: model.clone(),
                visual_status: status.into(),
                window_label: rec.window_label,
                updated_ms: chrono::Utc::now().timestamp_millis(),
            },
        );
        Ok(EventImageAnalysisResult {
            event_id,
            visual_status: status.into(),
            visual_summary: summary,
            visual_model: model,
        })
    }

    pub(super) fn load_saved_chat_sessions_unlocked(&self) -> Result<Vec<SavedChatSession>, UiError> {
        let doc = self
            .profile
            .protected_document("chat-sessions.aead", "desktop-chat-sessions-v1")
            .map_err(|_| unavailable())?;
        match doc.read() {
            Ok(Some(bytes)) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
            Ok(None) => Ok(vec![]),
            Err(_) => Ok(vec![]),
        }
    }

    pub(super) fn persist_saved_chat_sessions_unlocked(
        &self,
        sessions: &[SavedChatSession],
    ) -> Result<(), UiError> {
        let doc = self
            .profile
            .protected_document("chat-sessions.aead", "desktop-chat-sessions-v1")
            .map_err(|_| unavailable())?;
        let bytes = serde_json::to_vec(sessions).map_err(|_| unavailable())?;
        doc.write(&bytes).map_err(|_| unavailable())
    }

    pub(super) fn upsert_chat_session_in_list(
        sessions: &mut Vec<SavedChatSession>,
        session: &SavedChatSession,
    ) -> Result<(), UiError> {
        if session.id.trim().is_empty() || session.id.len() > 128 {
            return Err(error("invalid_session", "会话标识无效。"));
        }
        let mut sanitized = session.clone();
        sanitized.title = sanitized.title.chars().take(80).collect();
        if sanitized.updated_at_ms == 0 {
            sanitized.updated_at_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        }
        if sanitized.turns.len() > 120 {
            let drain = sanitized.turns.len() - 120;
            sanitized.turns.drain(..drain);
        }
        for turn in &mut sanitized.turns {
            if !turn.followups.is_empty() {
                turn.followups =
                    crate::chat_followups::sanitize_followups(turn.followups.iter().map(String::as_str));
            }
        }
        if let Some(existing) = sessions.iter_mut().find(|s| s.id == sanitized.id) {
            *existing = sanitized;
        } else {
            sessions.push(sanitized);
        }
        sessions.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
        sessions.truncate(64);
        Ok(())
    }

    pub(super) fn load_saved_chat_sessions(&self) -> Result<Vec<SavedChatSession>, UiError> {
        let _guard = self.chat_sessions_lock().lock().map_err(|_| unavailable())?;
        self.load_saved_chat_sessions_unlocked()
    }

    pub(super) fn list_chat_sessions(&self) -> Result<DesktopView, UiError> {
        let mut sessions = self.load_saved_chat_sessions()?;
        sessions.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
        Ok(DesktopView::ChatSessions { sessions })
    }

    pub(super) fn save_chat_session(&self, session: &SavedChatSession) -> Result<DesktopView, UiError> {
        let _guard = self.chat_sessions_lock().lock().map_err(|_| unavailable())?;
        let mut sessions = self.load_saved_chat_sessions_unlocked()?;
        Self::upsert_chat_session_in_list(&mut sessions, session)?;
        self.persist_saved_chat_sessions_unlocked(&sessions)?;
        Ok(DesktopView::ChatSessions { sessions })
    }

    pub(super) fn delete_chat_session(&self, session_id: &str) -> Result<DesktopView, UiError> {
        let _guard = self.chat_sessions_lock().lock().map_err(|_| unavailable())?;
        let mut sessions = self.load_saved_chat_sessions_unlocked()?;
        sessions.retain(|s| s.id != session_id);
        sessions.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
        self.persist_saved_chat_sessions_unlocked(&sessions)?;
        Ok(DesktopView::ChatSessions { sessions })
    }

    fn load_confirmed_people_meta_unlocked(
        &self,
    ) -> std::collections::BTreeMap<String, (Option<String>, Option<String>)> {
        let Ok(doc) = self
            .profile
            .protected_document("confirmed-people-meta.aead", "desktop-people-meta-v1")
        else {
            return Default::default();
        };
        match doc.read() {
            Ok(Some(bytes)) => serde_json::from_slice(&bytes).unwrap_or_default(),
            _ => Default::default(),
        }
    }

    pub(super) fn load_confirmed_people_meta(
        &self,
    ) -> std::collections::BTreeMap<String, (Option<String>, Option<String>)> {
        let Ok(_guard) = self.people_meta_lock().lock() else {
            return Default::default();
        };
        self.load_confirmed_people_meta_unlocked()
    }

    pub(super) fn save_confirmed_person_meta(
        &self,
        id: EntityId,
        identity: Option<&str>,
        project_role: Option<&str>,
    ) {
        let clean_id = identity.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let clean_role = project_role.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        if clean_id.is_none() && clean_role.is_none() {
            return;
        }
        let Ok(_guard) = self.people_meta_lock().lock() else {
            return;
        };
        let mut map = self.load_confirmed_people_meta_unlocked();
        let entry = map.entry(id.to_string()).or_insert((None, None));
        if clean_id.is_some() {
            entry.0 = clean_id;
        }
        if clean_role.is_some() {
            entry.1 = clean_role;
        }
        if let Ok(doc) = self
            .profile
            .protected_document("confirmed-people-meta.aead", "desktop-people-meta-v1")
            && let Ok(bytes) = serde_json::to_vec(&map)
        {
            let _ = doc.write(&bytes);
        }
    }

    pub(super) fn confirm_person_candidate(
        &self,
        name: &str,
        identity: Option<&str>,
        project_role: Option<&str>,
        aliases: &[String],
        expected_policy: Option<u64>,
    ) -> Result<DesktopView, UiError> {
        let clean = name.trim();
        if clean.is_empty() || clean.chars().count() > 64 {
            return Err(error("invalid_person", "人物姓名不能为空。"));
        }
        let stamp = self.profile.policy().cache_stamp().map_err(|_| unavailable())?;
        if !self.profile.memory_allowed(Stage::Persist)
            || expected_policy.is_some_and(|p| p != stamp.epochs.policy)
        {
            return Err(error("settings_changed", "请开启工作记忆并刷新后核对人物。"));
        }
        let pre_mention_ids = self.collect_unconfirmed_person_ids(clean);
        if let Ok(found) = self.modules.memory.find_entities(clean, None)
            && let Some(existing) = found.into_iter().find(|entry| {
                entry.entity.kind == memoweave_memory::EntityKind::Person
                    && entry.entity.redirected_to.is_none()
                    && entry.entity.name == clean
            })
        {
            self.save_confirmed_person_meta(existing.entity.id, identity, project_role);
            self.upgrade_unconfirmed_person_to_kb(clean, existing.entity.id, &pre_mention_ids);
            return Ok(DesktopView::PersonConfirmed {
                person: existing.entity.id,
                name: existing.entity.name,
            });
        }
        let id = EntityId::new();
        let clean_aliases: Vec<String> = aliases
            .iter()
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty() && a != clean && a.chars().count() <= 64)
            .take(8)
            .collect();
        self.modules
            .memory
            .create_entity(
                memoweave_memory::Entity {
                    id,
                    kind: memoweave_memory::EntityKind::Person,
                    name: clean.to_owned(),
                    scope_project: None,
                    aliases: clean_aliases,
                    redirected_to: None,
                },
                stamp.epochs,
            )
            .map_err(|_| unavailable())?;
        self.save_confirmed_person_meta(id, identity, project_role);
        self.upgrade_unconfirmed_person_to_kb(clean, id, &pre_mention_ids);
        Ok(DesktopView::PersonConfirmed {
            person: id,
            name: clean.to_owned(),
        })
    }

    pub(super) fn read_source_media_chunk_impl(
        &self,
        handle: &str,
        offset_bytes: u64,
        max_bytes: Option<u32>,
    ) -> Result<DesktopView, UiError> {
        self.event_details
            .media_chunk(handle, offset_bytes, max_bytes)
            .or_else(|err| {
                if err.code == "invalid_media_offset" {
                    Err(err)
                } else {
                    self.read_graph_media_chunk(handle, offset_bytes, max_bytes)
                }
            })
    }
}

#[cfg(test)]
mod media_chunk_tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use memoweave_lifecycle::retention::{RetentionClass, RetentionRegistration};
    use sha2::{Digest, Sha256};

    fn synthetic_wav(total_bytes: usize) -> Vec<u8> {
        assert!(total_bytes > 44);
        let data_len = (total_bytes - 44) as u32;
        let mut out = Vec::with_capacity(total_bytes);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(data_len + 36).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&16000u32.to_le_bytes());
        out.extend_from_slice(&32000u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..data_len {
            out.push(((i.wrapping_mul(31).wrapping_add(7)) & 0xff) as u8);
        }
        out
    }

    #[test]
    fn streams_5_5_mib_wav_in_chunks_with_byte_exact_reassembly_and_keeps_legacy_4_mib_cap() {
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

        let mic_res = Resource {
            channel: Channel::Microphone,
            id: "chunk-test-mic".into(),
        };
        {
            let snap = root.profile.policy().snapshot().unwrap();
            let mut grants = snap.grants;
            grants.push(Grant {
                id: GrantId::new(),
                permission: Permission::Memory,
                resources: std::collections::BTreeSet::from([mic_res.clone()]),
                purposes: std::collections::BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: std::collections::BTreeSet::new(),
                expires_at: None,
                revoked: false,
            });
            root.profile
                .policy()
                .replace_grants(snap.epochs.policy, grants, "test-grant-mic-chunk")
                .unwrap();
        }
        let wav = synthetic_wav((5 * 1024 + 512) * 1024); // 5.5 MiB
        let sha = format!("{:x}", Sha256::digest(&wav));
        let ts = now();
        let stamp = root.profile.policy().cache_stamp().unwrap();
        let src_ref = SourceRef {
            device_id: root.profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let record = SourceRecord {
            schema_version: 1,
            source: src_ref.clone(),
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: SourceKind::Microphone,
            resource: mic_res,
            display_name: "长录音测试 5.5MB".into(),
            mime_type: "audio/wav".into(),
            content_sha256: sha,
            content_bytes: wav.len() as u64,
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
                transcript: Availability::Unavailable { reason: UnavailableReason::Pending },
                excerpt: Availability::Unavailable { reason: UnavailableReason::Pending },
                image: Availability::Unavailable { reason: UnavailableReason::NotCollected },
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: stamp.epochs,
        };
        let stored = root
            .capture_admission
            .with_record(&record, Arc::new(|| true), || {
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
                        record.epochs.clone(),
                    )
                    .map_err(|_| unavailable())?;
                root.modules.sources.accept(record.clone(), &wav).map_err(|_| unavailable())
            })
            .unwrap();
        let (handle, kind) = root
            .event_details
            .issue_source_media_handle(&stored.source, &stored)
            .expect("5.5 MiB audio must receive a media handle");
        assert_eq!(kind, "audio");

        // Legacy ReadSourceMedia MUST still enforce the 4 MiB cap!
        assert!(root.event_details.media(handle).is_err());

        // Chunked ReadSourceMediaChunk streams all 5.5 MiB byte-exactly!
        let mut assembled = Vec::with_capacity(wav.len());
        let mut offset = 0u64;
        let mut chunks = 0u32;
        loop {
            let DesktopView::SourceMediaChunk {
                handle: h_out,
                source_revision,
                mime_type,
                total_bytes,
                offset_bytes,
                next_offset,
                done,
                base64,
            } = root
                .read_source_media_chunk_impl(&handle.to_string(), offset, Some(512 << 10))
                .unwrap()
            else { panic!() };
            assert_eq!(h_out, handle.to_string());
            assert_eq!(source_revision, stored.revision.revision_id.to_string());
            assert_eq!(mime_type, "audio/wav");
            assert_eq!(total_bytes, wav.len() as u64);
            assert_eq!(offset_bytes, offset);
            let piece = STANDARD.decode(&base64).unwrap();
            assert_eq!(next_offset, offset + piece.len() as u64);
            assembled.extend_from_slice(&piece);
            chunks += 1;
            offset = next_offset;
            if done {
                break;
            }
        }
        assert_eq!(chunks, 11, "5.5 MiB at 512 KiB/chunk = 11 chunks");
        assert_eq!(assembled, wav, "reassembled bytes must match original WAV byte-for-byte");
    }

    #[test]
    fn concurrent_chat_session_and_people_meta_writes_preserve_all_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let threads = 8usize;
        let barrier = Arc::new(std::sync::Barrier::new(threads));
        let mut handles = Vec::new();
        let mut person_ids = Vec::new();
        for i in 0..threads {
            let pid = EntityId::new();
            person_ids.push((i, pid));
            let root = root.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                let session = SavedChatSession {
                    id: format!("concurrent-session-{i}"),
                    title: format!("并发会话 {i}"),
                    backend: "builtin".into(),
                    model: Some("test-model".into()),
                    updated_at_ms: 1_700_000_000_000 + i as u64,
                    pinned: false,
                    custom_title: false,
                    source: None,
                    turns: vec![],
                };
                root.save_chat_session(&session).unwrap();
                root.save_confirmed_person_meta(
                    pid,
                    Some(&format!("身份-{i}")),
                    Some(&format!("角色-{i}")),
                );
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let sessions = root.load_saved_chat_sessions().unwrap();
        assert_eq!(sessions.len(), threads);
        for i in 0..threads {
            assert!(sessions.iter().any(|s| s.id == format!("concurrent-session-{i}")));
        }
        let people = root.load_confirmed_people_meta();
        assert_eq!(people.len(), threads);
        for (i, pid) in person_ids {
            assert_eq!(
                people.get(&pid.to_string()),
                Some(&(Some(format!("身份-{i}")), Some(format!("角色-{i}"))))
            );
        }
    }
}
