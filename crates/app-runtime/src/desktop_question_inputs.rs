//! Explicit native re-admission into one question scope. Serialized IDs select
//! actual staged sources; they never supply resource, text, revision or grants.
use super::*;
use memoweave_retrieval::cache::ContextInput;
use zeroize::Zeroizing;
fn selected_units<'a>(
    view: &'a RepresentationView,
    kind: &SourceKind,
) -> Result<Vec<&'a ParsedUnit>, UiError> {
    if *kind == SourceKind::ImportedImage
        && let Some(full) =
            memoweave_ingestion::import_media::image_text_projection(view).map_err(|_| failed())?
    {
        return Ok(vec![full]);
    }
    Ok(view
        .units
        .iter()
        .filter(|u| !u.text.trim().is_empty())
        .collect())
}
impl DesktopImports {
    pub fn begin_question(&self, ids: &[RunId], provider: &str) -> Result<RunId, UiError> {
        let _serial = self
            .serial
            .try_lock()
            .map_err(|_| error("import_busy", "资料正在处理，请稍后发送。"))?;
        if ids.len() > 8 || ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
            return Err(failed());
        }
        if ids.is_empty() {
            return self.temporary.open_question().map_err(|_| failed());
        }
        if self
            .question_inputs
            .lock()
            .map_err(|_| failed())?
            .values()
            .any(|q| q.inputs.iter().any(|f| ids.contains(&f.id)))
        {
            return Err(error(
                "input_already_used",
                "资料已交给另一个问题，请重新选择。",
            ));
        }
        let mut inputs = vec![];
        let mut resources = BTreeSet::new();
        let mut count = 0usize;
        let mut retained_bytes = 0u64;
        for id in ids {
            let (record, view) = self.temporary_source(*id)?;
            let UseScope::RunOnly { run_id } = record.use_scope else {
                return Err(failed());
            };
            let nonempty = selected_units(&view, &record.kind)?.len();
            count += nonempty;
            retained_bytes = retained_bytes
                .saturating_add(record.content_bytes)
                .saturating_add(view.units.iter().map(|u| u.text.len() as u64).sum::<u64>());
            if nonempty == 0
                || count > 32
                || view.extensions.iter().any(|e| {
                    e.namespace != "ING.import"
                        || e.schema_version != 1
                        || !e.dependencies.is_empty()
                        || e.artifact != TextArtifact::Excerpt
                        || self.client.as_ref().is_none_or(|client| {
                            e.payload["parser_version"].as_str() != Some(client.identity())
                        })
                }) && !self.valid_raw_audio(&record, &view)
            {
                return Err(error(
                    "question_input_needs_processing",
                    "所选资料还没有可用文字，或片段较多，请先完成识别或分阶段选取。",
                ));
            }
            resources.insert(record.resource);
            inputs.push(QuestionInput {
                id: *id,
                run: run_id,
                source: record.source,
                revision: record.revision,
            });
        }
        let existing = self
            .question_inputs
            .lock()
            .map_err(|_| failed())?
            .values()
            .map(|q| q.retained_bytes)
            .sum::<u64>();
        if retained_bytes > 16 << 20 || existing.saturating_add(retained_bytes) > 64 << 20 {
            return Err(error(
                "question_inputs_full",
                "本次或在途问题资料已达临时问答额度，请清除较早问题或分阶段选取。",
            ));
        }
        let run = self.temporary.open_question().map_err(|_| failed())?;
        let result = (|| {
            let snapshot = self.profile.policy().snapshot().map_err(|_| failed())?;
            if !crate::desktop_agent::allowed(&self.profile, provider) {
                return Err(error("chat_not_ready", "Codex 问答授权已关闭。"));
            }
            let older = self
                .question_inputs
                .lock()
                .map_err(|_| failed())?
                .keys()
                .copied()
                .collect::<BTreeSet<_>>();
            let mut grants = snapshot
                .grants
                .into_iter()
                .filter(
                    |g| !matches!(g.use_scope,UseScope::RunOnly{run_id} if older.contains(&run_id)),
                )
                .collect::<Vec<_>>();
            for permission in [Permission::Memory, Permission::Cloud] {
                grants.push(Grant {
                    id: GrantId::new(),
                    permission,
                    resources: resources.clone(),
                    purposes: BTreeSet::from(["work_question".into()]),
                    use_scope: UseScope::RunOnly { run_id: run },
                    external_providers: BTreeSet::from([provider.into()]),
                    expires_at: Some(chrono::Utc::now() + chrono::Duration::minutes(30)),
                    revoked: false,
                });
            }
            self.profile
                .policy()
                .replace_grants(
                    snapshot.epochs.policy,
                    grants,
                    "user-send-explicit-question-attachments",
                )
                .map_err(|_| error("settings_changed", "授权已变化，请刷新后重新发送。"))?;
            self.question_inputs.lock().map_err(|_| failed())?.insert(
                run,
                QuestionInputs {
                    retained_bytes,
                    inputs,
                    resolved: None,
                },
            );
            Ok(run)
        })();
        if result.is_err() {
            let _ = self.temporary.close(run);
        }
        result
    }
    pub fn resolve_question(
        &self,
        run: RunId,
        ids: &[RunId],
        epochs: &Epochs,
    ) -> Result<Vec<ContextInput>, UiError> {
        if ids.is_empty() {
            return if self
                .question_inputs
                .lock()
                .map_err(|_| failed())?
                .contains_key(&run)
            {
                Err(failed())
            } else {
                Ok(vec![])
            };
        }
        let mut questions = self.question_inputs.lock().map_err(|_| failed())?;
        let question = questions.get_mut(&run).ok_or_else(failed)?;
        if question.inputs.iter().map(|i| i.id).collect::<Vec<_>>() != ids
            || !self.temporary.allows(run)
        {
            return Err(failed());
        }
        if let Some(resolved) = &question.resolved {
            return Ok(resolved.clone());
        }
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        if stamp.epochs != *epochs {
            return Err(failed());
        }
        let mut resolved = vec![];
        for input in &question.inputs {
            let old_scope = UseScope::RunOnly { run_id: input.run };
            let (mut record, mut view) = self.temporary_source(input.id)?;
            if record.source != input.source || record.revision != input.revision {
                return Err(failed());
            }
            let bytes = Zeroizing::new(
                self.sources
                    .raw_bytes(&input.source, &old_scope)
                    .map_err(|_| failed())?,
            );
            record.source = SourceRef {
                device_id: self.profile.identity().device,
                stream_id: StreamId::new(),
                sequence: 1,
            };
            record.revision = RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            };
            record.use_scope = UseScope::RunOnly { run_id: run };
            record.epochs = epochs.clone();
            record.processing = ProcessingState::Received;
            record.time.recorded_at = mark();
            let pending = Availability::Unavailable {
                reason: UnavailableReason::Pending,
            };
            record.availability = SourceAvailability {
                raw: Availability::Available,
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            };
            self.temporary.admit_source(&record).map_err(|_| failed())?;
            let record = self.sources.accept(record, &bytes).map_err(|_| failed())?;
            if view
                .extensions
                .iter()
                .any(|e| e.namespace == memoweave_speech::TRANSCRIPT_NAMESPACE)
            {
                let identity = self.speech.identity().ok_or_else(failed)?;
                memoweave_speech::raw_import::rebind_raw_import(
                    &mut view,
                    &record.source,
                    &identity,
                )
                .map_err(|_| failed())?;
            }
            view.source = record.source.clone();
            view.revision = record.revision.clone();
            let live = || {
                self.temporary.allows(run)
                    && self.temporary.allows(input.run)
                    && self.profile.policy().cache_is_current(&stamp)
                    && self
                        .sources
                        .current(&input.source, &old_scope)
                        .is_ok_and(|r| r.revision == input.revision)
            };
            let record = self
                .sources
                .publish_representation_checked(
                    &record.source,
                    &record.revision,
                    view.clone(),
                    !view.gaps.is_empty(),
                    |_| live(),
                )
                .map_err(|_| failed())?;
            for unit in selected_units(&view, &record.kind)? {
                if unit.text.trim().is_empty() {
                    continue;
                }
                resolved.push(ContextInput {
                    reference: EvidenceRef {
                        source: record.source.clone(),
                        source_revision: record.revision.clone(),
                        locator: EvidenceLocator::Text {
                            unit: unit.unit.clone(),
                            start_char: 0,
                            end_char: unit.text.chars().count().try_into().map_err(|_| failed())?,
                        },
                    },
                    stored_scope: record.use_scope.clone(),
                });
            }
        }
        // All copies have current native proofs before any old source is closed.
        // The user's send operation re-admits the exact bytes into this question;
        // it does not relax RET's prohibition on cross-run source references.
        question.resolved = Some(resolved.clone());
        let ids = question.inputs.iter().map(|i| i.id).collect::<Vec<_>>();
        drop(questions);
        for id in ids {
            self.close_original_input(id)?;
        }
        Ok(resolved)
    }
    fn valid_raw_audio(&self, record: &SourceRecord, view: &RepresentationView) -> bool {
        if record.kind != SourceKind::ImportedAudio
            || !view.extensions.iter().all(|e| {
                e.dependencies.is_empty()
                    && ((e.namespace == "ING.import"
                        && e.schema_version == 1
                        && e.artifact == TextArtifact::Excerpt
                        && self.client.as_ref().is_some_and(|c| {
                            e.payload["parser_version"].as_str() == Some(c.identity())
                        }))
                        || (e.namespace == memoweave_speech::TRANSCRIPT_NAMESPACE
                            && e.schema_version == 1
                            && e.artifact == TextArtifact::Transcript))
            })
        {
            return false;
        }
        self.speech
            .identity()
            .is_some_and(|id| memoweave_speech::raw_import::validate_raw_import(view, &id).is_ok())
    }
    fn close_original_input(&self, id: RunId) -> Result<bool, UiError> {
        let entry = self
            .temporary_files
            .lock()
            .map_err(|_| failed())?
            .get(&id)
            .cloned();
        let Some((run, _, _)) = entry else {
            return Ok(true);
        };
        let complete = self.temporary.close(run).is_ok_and(|r| r.complete);
        if complete {
            self.temporary_files
                .lock()
                .map_err(|_| failed())?
                .remove(&id);
        }
        Ok(complete)
    }
    pub fn close_question(&self, run: RunId) -> Result<bool, UiError> {
        let complete = self.temporary.close(run).is_ok_and(|r| r.complete);
        let ids = self
            .question_inputs
            .lock()
            .map_err(|_| failed())?
            .get(&run)
            .map_or(vec![], |q| {
                q.inputs.iter().map(|i| i.id).collect::<Vec<_>>()
            });
        let mut inputs_complete = true;
        for id in &ids {
            inputs_complete = self.close_original_input(*id)? && inputs_complete;
        }
        if !complete || !inputs_complete {
            return Ok(false);
        }
        if !ids.is_empty() {
            let snapshot = self.profile.policy().snapshot().map_err(|_| failed())?;
            let grants = snapshot
                .grants
                .iter()
                .filter(|g| g.use_scope != (UseScope::RunOnly { run_id: run }))
                .cloned()
                .collect::<Vec<_>>();
            if grants.len() != snapshot.grants.len() {
                self.profile
                    .policy()
                    .replace_grants(
                        snapshot.epochs.policy,
                        grants,
                        "close-question-attachment-grants",
                    )
                    .map_err(|_| failed())?;
            }
            self.question_inputs
                .lock()
                .map_err(|_| failed())?
                .remove(&run);
        }
        Ok(true)
    }
}
