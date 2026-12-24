//! Select authorized native instances and stage a configured Pi proposal.
use super::*;
use memoweave_model_gateway::{ModelProvider, llm_settings::LlmRoute};

impl DesktopRoot {
    fn preparation_example_entry(
        &self,
        example: &ExampleRecord,
        epochs: &Epochs,
    ) -> BuiltinPreparationExample {
        let project_label = example
            .input
            .parameters
            .iter()
            .find_map(|parameter| match &parameter.value {
                ParameterValue::Entity { value } if parameter.key == "project" => {
                    self.context_builder.project_label(*value).ok()
                }
                _ => None,
            });
        let (kind, label) = if example.kind == ExampleKind::ExecutedNormal {
            let label = example.input.event_ids.first().and_then(|event| {
                let copy = crate::preparation_example::PreparationExample::read(
                    *event,
                    epochs,
                    &self.modules.outcomes,
                    &self.modules.sources,
                    &self.saved_proofs,
                )
                .ok()?;
                self.modules
                    .sources
                    .current(&copy.copy.source, &SCOPE)
                    .ok()
                    .map(|source| source.display_name)
            });
            (
                "executed_normal",
                label.unwrap_or_else(|| "已回读的草稿副本".into()),
            )
        } else {
            (
                "executed_exception",
                crate::preparation_example::MISSING_FILE_TRACE.into(),
            )
        };
        BuiltinPreparationExample {
            id: example.id,
            kind: kind.into(),
            label,
            occurred: example.occurred.clone(),
            project_label,
        }
    }

    pub(super) fn method_view(
        &self,
        record: MethodRecord,
        epochs: &Epochs,
    ) -> Result<BuiltinMethodEntry, UiError> {
        let provenance = if record.independently_authored {
            None
        } else {
            self.modules
                .examples
                .candidate(record.candidate, &SCOPE, epochs)
                .ok()
                .and_then(|candidate| {
                    let examples = candidate
                        .result
                        .examples
                        .iter()
                        .map(|id| {
                            let example = self.modules.examples.get(*id, &SCOPE, epochs).ok()?;
                            let entry = self.preparation_example_entry(&example, epochs);
                            Some((example, entry))
                        })
                        .collect::<Option<Vec<_>>>()?;
                    let entries_for = |references: &[EvidenceRef]| {
                        examples
                            .iter()
                            .filter(|(example, _)| {
                                example.input.evidence.iter().any(|parent| {
                                    references.iter().any(|reference| {
                                        reference.source == parent.source
                                            && reference.source_revision == parent.source_revision
                                    })
                                })
                            })
                            .map(|(_, entry)| entry.clone())
                            .collect::<Vec<_>>()
                    };
                    let draft = &record.procedure.draft;
                    Some(BuiltinMethodProvenance {
                        model: candidate.result.model_identity,
                        steps: draft
                            .steps
                            .iter()
                            .map(|step| entries_for(&step.evidence))
                            .collect(),
                        exceptions: draft
                            .exceptions
                            .iter()
                            .map(|exception| entries_for(&exception.evidence))
                            .collect(),
                        unknowns: draft.unknowns.clone(),
                    })
                })
        };
        view(record, &self.context_builder, provenance)
    }

    pub(in crate::desktop_root) fn preparation_examples(
        &self,
        after: Option<EntityId>,
    ) -> Result<DesktopView, UiError> {
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let (examples, next, model) = if self.profile.memory_allowed(Stage::QueryDisplay) {
            let (records, next) = self
                .modules
                .examples
                .executed_library(after, &stamp.epochs)
                .map_err(|_| unavailable())?;
            let model = self.choice_store().ok().and_then(|store| {
                let selected = store.snapshot().ok()?;
                let (settings, ready, _) = self.llm.snapshot().ok()?;
                let choice = settings.choice?;
                if !selected.choice.is_pi()
                    || !ready
                    || !self.profile.memory_allowed(Stage::Persist)
                    || !crate::desktop_pi::memory_access(&self.profile, &self.llm)
                {
                    return None;
                }
                Some(BuiltinMethodModel {
                    provider: choice.provider,
                    name: choice.model,
                    external: choice.route == LlmRoute::ExternalHttps,
                    agent_revision: selected.revision,
                    model_revision: settings.revision,
                })
            });
            let entries = records
                .iter()
                .map(|example| self.preparation_example_entry(example, &stamp.epochs))
                .collect();
            (entries, next, model)
        } else {
            (vec![], None, None)
        };
        if !self.profile.policy().cache_is_current(&stamp)
            || stamp.epochs.deletion != self.lifecycle.deletion_epoch()
        {
            return Err(unavailable());
        }
        Ok(DesktopView::PreparationExampleLibrary {
            examples,
            next,
            model,
            policy_revision: stamp.epochs.policy,
        })
    }

    pub(in crate::desktop_root) fn extract_builtin_method(
        &self,
        input: &BuiltinMethodExtraction,
    ) -> Result<DesktopView, UiError> {
        let _job = self.method_extraction.try_lock().map_err(|_| {
            error(
                "method_extraction_busy",
                "正在提炼工作方法，请等待本次完成。",
            )
        })?;
        self.ensure_agent_choice(true)?;
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let epochs = self.method_write_stamp()?;
        if epochs != stamp.epochs || epochs.policy != input.expected_policy {
            return Err(unavailable());
        }
        let purpose = input.purpose.trim();
        let mut ids = input.examples.clone();
        ids.sort_unstable();
        ids.dedup();
        if ids.len() != input.examples.len()
            || !(3..=8).contains(&ids.len())
            || purpose.is_empty()
            || purpose.len() > 1024
            || purpose.contains('\0')
        {
            return Err(invalid());
        }
        let records = ids
            .iter()
            .map(|id| self.modules.examples.get(*id, &SCOPE, &epochs))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| unavailable())?;
        let normals = records
            .iter()
            .filter(|record| record.kind == ExampleKind::ExecutedNormal)
            .count();
        let exceptions = records
            .iter()
            .filter(|record| record.kind == ExampleKind::ExecutedException)
            .count();
        if normals < 2 || exceptions == 0 || normals + exceptions != records.len() {
            return Err(error(
                "method_examples_insufficient",
                "请选择至少两个独立的常规实例和一个已核对的例外。",
            ));
        }
        let selection = self.choice_store()?.clone();
        let selected = selection.snapshot().map_err(|_| unavailable())?;
        let (settings, ready, _) = self.llm.snapshot()?;
        if selected.revision != input.expected_agent
            || !selected.choice.is_pi()
            || settings.revision != input.expected_model
            || !ready
            || settings.choice.is_none()
        {
            return Err(error(
                "method_model_changed",
                "Pi 模型设置已变化，请刷新实例后重新核对。",
            ));
        }
        let auth = self.llm.authentication_stamp()?;
        let profile = self.profile.clone();
        let llm = self.llm.clone();
        let model_revision = settings.revision;
        let live: crate::work_registry::WorkGate = Arc::new(move || {
            profile.policy().cache_is_current(&stamp)
                && profile.memory_allowed(Stage::Persist)
                && crate::desktop_pi::memory_access(&profile, &llm)
                && selection.snapshot().is_ok_and(|current| {
                    current.revision == selected.revision && current.choice.is_pi()
                })
                && llm
                    .snapshot()
                    .is_ok_and(|(current, ready, _)| ready && current.revision == model_revision)
                && llm
                    .authentication_stamp()
                    .is_ok_and(|current| current == auth)
        });
        let references = records
            .into_iter()
            .flat_map(|record| {
                let mut references = record.input.evidence;
                references.extend(record.input.parameters.into_iter().filter_map(|parameter| {
                    match parameter.value {
                        ParameterValue::FileReference { value } => Some(value),
                        _ => None,
                    }
                }));
                references
            })
            .collect::<Vec<_>>();
        let profile = self.profile.clone();
        let sources = self.modules.sources.clone();
        let llm = self.llm.clone();
        let sources_allowed: crate::work_registry::WorkGate = Arc::new(move || {
            references.iter().all(|reference| {
                crate::desktop_pi::evidence_egress(&profile, &llm, &sources, reference)
            })
        });
        if !live() || !sources_allowed() {
            return Err(error(
                "method_sources_not_allowed",
                "所选实例或其原始依据未获当前模型的使用许可。",
            ));
        }
        let runtime = self.llm.runtime()?;
        let store = self.llm.shared_store()?;
        let request = MethodExtractionRequest {
            operation: input.operation,
            examples: ids,
            scope: MethodScope {
                project: None,
                audience: None,
                purpose: purpose.into(),
            },
            use_scope: SCOPE,
            at: now(),
            epochs: epochs.clone(),
        };
        self.works
            .execute_agent(SCOPE, live, |work| {
                let provider = Arc::new(
                    crate::structured_pi::PiStructuredProvider::new(
                        runtime,
                        store,
                        &settings,
                        work,
                        sources_allowed,
                    )
                    .map_err(|_| unavailable())?,
                );
                let active = || provider.is_live();
                let saved = if let Some(saved) = self
                    .modules
                    .examples
                    .candidate_for_operation(request.operation, &SCOPE, &epochs)
                    .map_err(|_| unavailable())?
                {
                    if saved.result.examples != request.examples
                        || saved.result.model_identity != provider.model_identity()
                        || saved.result.candidate.draft.scope.purpose != request.scope.purpose
                    {
                        return Err(unavailable());
                    }
                    saved
                } else {
                    let permit = provider.clone();
                    let extractor = MethodExtractor::new(
                        provider.clone(),
                        self.modules.examples.clone(),
                        self.modules.sources.clone(),
                        Arc::new(move |_| permit.is_live()),
                    )
                    .map_err(|_| unavailable())?;
                    let result = extractor.extract(&request).map_err(|_| {
                        error(
                            "method_extraction_failed",
                            "当前模型未生成可核对的候选。请核对实例或重试。",
                        )
                    })?;
                    self.modules
                        .examples
                        .save_candidate_guarded(request.operation, result, &epochs, &active)
                        .map_err(|_| unavailable())?
                };
                let record = self
                    .modules
                    .methods
                    .adopt_candidate_guarded(
                        request.operation,
                        saved.result.candidate.revision.entity_id,
                        &SCOPE,
                        &epochs,
                        &active,
                    )
                    .map_err(|_| unavailable())?;
                Ok(DesktopView::BuiltinMethodChanged {
                    method: Box::new(self.method_view(record, &epochs)?),
                    policy_revision: epochs.policy,
                })
            })
            .map_err(|_| unavailable())?
    }
}
