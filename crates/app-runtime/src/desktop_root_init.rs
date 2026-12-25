//! DesktopRoot profile boot, service wiring, and initialization.
use super::*;

fn profile_error(e: ProfileError) -> UiError {
    match e {
        ProfileError::AlreadyOpen => error(
            "profile_already_open",
            "本机资料正在另一个织记窗口中使用，请先切回该窗口。",
        ),
        ProfileError::InvalidPath => error(
            "profile_path_invalid",
            "本机资料位置无效，请使用本地磁盘目录。",
        ),
        ProfileError::Incomplete | ProfileError::Authentication => error(
            "profile_needs_recovery",
            "本机资料未能验证，请保留原有资料并恢复后重试。",
        ),
        ProfileError::UnsupportedSchema => error(
            "profile_schema_unsupported",
            "当前织记不支持这份资料库版本，请使用匹配的织记版本打开。",
        ),
        ProfileError::ControlRecoveryRequired => error(
            "profile_control_recovery_required",
            "无法核对本机资料与当前删除、授权记录。请恢复匹配的资料库和控制记录后重试。",
        ),
        ProfileError::PrimaryRetired => error(
            "profile_primary_retired",
            "这份资料库已停止写入。请核对交接记录，并在接收电脑完成恢复。",
        ),
        _ => error(
            "profile_unavailable",
            "暂时无法打开本机资料，请检查磁盘后重试。",
        ),
    }
}

impl DesktopRoot {
    pub fn open(directory: &Path, initial_event: Option<EntityId>) -> Result<Arc<Self>, UiError> {
        Self::open_with_import_runtime(directory, initial_event, None)
    }
    pub fn open_with_import_runtime(
        directory: &Path,
        initial_event: Option<EntityId>,
        client: Option<Arc<memoweave_ingestion::importers::ImportWorkerClient>>,
    ) -> Result<Arc<Self>, UiError> {
        Self::open_with_import_monitor(directory, initial_event, client, Arc::new(|_| {}))
    }
    /// Native technical observer; no input bytes, names or process handle is
    /// serialized to UI. Observer must be bounded in normal use.
    pub fn open_with_import_monitor(
        directory: &Path,
        initial_event: Option<EntityId>,
        client: Option<Arc<memoweave_ingestion::importers::ImportWorkerClient>>,
        monitor: Arc<dyn Fn(memoweave_ingestion::importers::ImportProgress) + Send + Sync>,
    ) -> Result<Arc<Self>, UiError> {
        let profile = LocalProfile::open(directory).map_err(profile_error)?;
        let controls=crate::desktop_global_control::DesktopGlobalControl::open(profile.clone())?;
        let import_slot: Arc<Mutex<Option<Weak<crate::desktop_imports::DesktopImports>>>> =
            Arc::new(Mutex::new(None));
        let audio_slot: Arc<Mutex<Option<Weak<crate::desktop_audio::DesktopAudio>>>> =
            Arc::new(Mutex::new(None));
        let screen_slot: Arc<Mutex<Option<Weak<crate::desktop_screen::DesktopScreen>>>> =
            Arc::new(Mutex::new(None));
        let temporary_slot: Arc<Mutex<Option<Weak<crate::temporary_runs::TemporaryRuns>>>> =
            Arc::new(Mutex::new(None));
        let context_slot: Arc<
            Mutex<Option<Weak<memoweave_retrieval::context_builder::ContextBuilder>>>,
        > = Arc::new(Mutex::new(None));
        let storage = profile.storage();
        let slot: Arc<Mutex<Option<Weak<DeletionCoordinator>>>> = Arc::new(Mutex::new(None));
        let actual = slot.clone();
        let policy = profile.clone();
        let cleanup = slot.clone();
        let approvals = RootLifecycleAuthority::new(
            Arc::new(move || {
                let stamp = policy.policy().cache_stamp().ok()?;
                let life = actual.lock().ok()?.as_ref()?.upgrade()?;
                Some(Epochs {
                    policy: stamp.epochs.policy,
                    deletion: life.deletion_epoch(),
                })
            }),
            Arc::new(move |c| {
                cleanup
                    .lock()
                    .ok()
                    .and_then(|s| s.as_ref().and_then(Weak::upgrade))
                    .is_some_and(|l| l.permits_cleanup(c))
            }),
        );
        let authorizer = approvals.clone();
        let authority: LifecycleAuthority = Arc::new(move |c| authorizer.allows(c));
        let works = RootWorkRegistry::with_stop_signal(64,controls.signal.clone()).map_err(|_| unavailable())?;
        if controls.blocked(){works.suspend().map_err(|_|unavailable())?;}
        let user_input_admission = crate::native_user_input::UserInputAdmission::new();
        let user_source_admission = user_input_admission.clone();
        let capture_admission = crate::desktop_capture_admission::CaptureAdmission::with_stop_signal(controls.signal.clone());
        let artifact_admission=crate::artifact_admission::ArtifactAdmission::new();
        let artifact_source_admission=artifact_admission.clone();
        let capture_source_admission = capture_admission.clone();
        let voice_admission = Arc::new(crate::speaker_voice::VoiceAdmission::default());
        let voice_source_admission = voice_admission.clone();
        let life = slot.clone();
        let access = profile.clone();
        let raw = profile.clone();
        let raw_life = slot.clone();
        let text = profile.clone();
        let import_access = import_slot.clone();
        let temp_access = temporary_slot.clone();
        let temp_raw = temporary_slot.clone();
        let temp_text = temporary_slot.clone();
        let source_writer = storage.module_writer("ING").map_err(|_| unavailable())?;
        let source_view = storage.read_view();
        let blobs = Arc::new(profile.blobs().map_err(profile_error)?);
        let proof = crate::artifact_registration::SavedProofRegistry::open(
            profile
                .protected_document("saved-proofs.aead", "OPS-saved-proofs-v1")
                .map_err(profile_error)?,
        )
        .map_err(|_| unavailable())?;
        let artifact_source_proofs=proof.clone();
        let artifact_text_proofs=proof.clone();
        let artifact_text_admission=artifact_admission.clone();
        let sources = Arc::<SourceStore>::new_cyclic(|weak| {
            let own = weak.clone();
            let artifact_text_source=weak.clone();
            SourceStore::new(
                source_writer,
                source_view,
                blobs,
                Arc::new(move |record, stage| {
                    let Some(current_life) = life
                        .lock()
                        .ok()
                        .and_then(|s| s.as_ref().and_then(Weak::upgrade))
                    else {
                        return false;
                    };
                    if !current_life.allows_source(&record.source) {
                        return false;
                    }
                    if stage == Stage::QueryDisplay {
                        let group = own
                            .upgrade()
                            .and_then(|s| s.lifecycle_identity(&record.source).ok());
                        if group.is_none_or(|g| {
                            !current_life.allows_canonical_group(&g.canonical_group)
                        }) {
                            return false;
                        }
                    }
                    if stage==Stage::QueryDisplay&&crate::cleanup_scope::permits(access.identity().profile){return true}
                    if !access.source_custody_allows(record) {
                        return false;
                    }
                    if record.kind==SourceKind::AgentArtifact {
                        // Outcome adoption reads the committed copy while its producer
                        // permit is still open. Prefer the immutable readback proof so
                        // that this read does not revalidate the agent's whole context.
                        let verified_copy = stage == Stage::QueryDisplay
                            && own.upgrade().is_some_and(|sources| {
                                artifact_source_proofs.readable(record, &sources)
                            });
                        let current = verified_copy || artifact_source_admission.source(record, stage);
                        if !current{return false}
                        return access.policy().cache_stamp().is_ok_and(|s|s.epochs.deletion==current_life.deletion_epoch())
                            && match record.use_scope {
                                UseScope::LongTerm=>access.memory_allowed(stage),
                                UseScope::RunOnly {run_id}=>temp_access.lock().ok().and_then(|s|s.as_ref().and_then(Weak::upgrade)).is_some_and(|t|t.allows(run_id)),
                            };
                    }
                    if matches!(record.use_scope, UseScope::RunOnly { .. }) {
                        return access
                            .policy()
                            .cache_stamp()
                            .is_ok_and(|s| s.epochs.deletion == current_life.deletion_epoch())
                            && temp_access
                                .lock()
                                .ok()
                                .and_then(|s| s.as_ref().and_then(Weak::upgrade))
                                .is_some_and(|t| t.permits_source(record, stage));
                    }
                    if stage != Stage::QueryDisplay
                        && !user_source_admission.allows(record, stage)
                        && !capture_source_admission.allows(record, stage)
                        && !(stage == Stage::Parse && voice_source_admission.permits_audio_read(record))
                        && !import_access
                            .lock()
                            .ok()
                            .and_then(|s| s.as_ref().and_then(Weak::upgrade))
                            .is_some_and(|i| i.permits(record, stage))
                    {
                        return false;
                    }
                    if stage == Stage::QueryDisplay
                        && crate::cleanup_scope::permits(access.identity().profile)
                    {
                        return true;
                    }
                    if !access.memory_allowed(stage) {
                        return false;
                    }
                    access.policy().cache_stamp().is_ok_and(|stamp| {
                        stamp.epochs.deletion == current_life.deletion_epoch()
                            && access
                                .policy()
                                .decide(
                                    &ScopeQuery {
                                        stage,
                                        resource: record.resource.clone(),
                                        purpose: "work_memory".into(),
                                        use_scope: record.use_scope.clone(),
                                        route: DataRoute::LocalProcess,
                                        epochs: stamp.epochs.clone(),
                                    },
                                    chrono::Utc::now(),
                                )
                                .is_ok_and(|d| d.allowed)
                            && access.policy().cache_is_current(&stamp)
                    })
                }),
            )
            .with_binary_access_gate(proof.binary_gate(
                weak.clone(),
                Arc::new(move |record| {
                    raw_life
                        .lock()
                        .ok()
                        .and_then(|s| s.as_ref().and_then(Weak::upgrade))
                        .is_some_and(|l| l.allows_binary(&record.source))
                        && (if matches!(record.use_scope, UseScope::RunOnly { .. }) {
                            temp_raw
                                .lock()
                                .ok()
                                .and_then(|s| s.as_ref().and_then(Weak::upgrade))
                                .is_some_and(|t| if let UseScope::RunOnly {run_id}=record.use_scope {record.kind==SourceKind::AgentArtifact&&t.allows(run_id)||t.permits_source(record,Stage::Parse)}else{false})
                        } else {
                            raw.retention()
                                .allows(&binary_retention_key(&record.source))
                        })
                }),
            ))
            .with_text_retention_gate(Arc::new(move |record| {
                if matches!(record.use_scope, UseScope::RunOnly { .. }) {
                    temp_text
                        .lock()
                        .ok()
                        .and_then(|s| s.as_ref().and_then(Weak::upgrade))
                        .is_some_and(|t| if let UseScope::RunOnly {run_id}=record.use_scope {
                            if record.kind==SourceKind::AgentArtifact {
                                t.allows(run_id)&&(artifact_text_admission.source(record,Stage::QueryDisplay)||artifact_text_source.upgrade().is_some_and(|s|artifact_text_proofs.readable(record,&s)))
                            }else{t.permits_source(record,Stage::QueryDisplay)}
                        }else{false})
                } else {
                    text.retention().allows(&text_retention_key(&record.source))
                }
            }))
            .with_binary_retention(Arc::new(|| chrono::Utc::now().timestamp_millis()))
            .expect("Root migrations include ING binary retention")
        });
        let catalog_access = profile.clone();
        let catalog_sources = sources.clone();
        let recovered_entities = profile.published_work().map(|work| work.entities.clone());
        let memory = MemoryRepository::new(
                storage.module_writer("MEM").map_err(|_| unavailable())?,
                storage.read_view(),
                sources.clone(),
                Arc::new(move |entity| {
                    crate::cleanup_scope::permits(catalog_access.identity().profile)
                        || catalog_access.memory_allowed(Stage::QueryDisplay)
                            && recovered_entities.as_ref().is_none_or(|evidence| {
                                evidence.permits(entity.id, catalog_sources.as_ref())
                            })
                }),
            )
            .map_err(|_| unavailable())?
            .with_lifecycle_authority(authority.clone());
        let memory = Arc::new(if let Some(work) = profile.published_work() {
            memory.with_published_recovery(work.memory.clone())
        } else {
            memory
        });
        let observation_admission = crate::desktop_observations::ObservationAdmission::new();
        let observation_write = observation_admission.clone();
        let artifact_observation=artifact_admission.clone();
        let episodes = Arc::new(EpisodeStore::new(
            storage.module_writer("UND").map_err(|_| unavailable())?,
            storage.read_view(),
            sources.clone(),
            Arc::new(move |input| observation_write.allows(input)||artifact_observation.observation(input)),
        ));
        let scope_profile = profile.clone();
        let scope_life = slot.clone();
        let scope_temp = temporary_slot.clone();
        let scope_read: crate::desktop_modules::ScopeRead = Arc::new(move |scope, epochs| {
            let Ok(stamp) = scope_profile.policy().cache_stamp() else {
                return false;
            };
            stamp.epochs == *epochs
                && scope_life
                    .lock()
                    .ok()
                    .and_then(|s| s.as_ref().and_then(Weak::upgrade))
                    .is_some_and(|l| l.deletion_epoch() == epochs.deletion)
                && match scope {
                    UseScope::LongTerm => scope_profile.memory_allowed(Stage::QueryDisplay),
                    UseScope::RunOnly { run_id } => scope_temp
                        .lock()
                        .ok()
                        .and_then(|s| s.as_ref().and_then(Weak::upgrade))
                        .is_some_and(|t| t.allows(*run_id)),
                }
        });
        let review_profile = profile.clone();
        let review_scope = scope_read.clone();
        let review_runs = temporary_slot.clone();
        let reviews = Arc::new(
            memoweave_understanding::project_reviews::ProjectReviewStore::new(
                storage.module_writer("UND").map_err(|_| unavailable())?,
                storage.read_view(),
                sources.clone(),
                memory.clone(),
                Arc::new(move |command| {
                    review_profile.memory_allowed(Stage::Persist)
                        && review_scope(&command.intent.use_scope, &command.intent.epochs)
                }),
            )
            .map_err(|_| unavailable())?
            .with_run_gate(Arc::new(move |run| {
                review_runs.lock().ok()
                    .and_then(|slot| slot.as_ref().and_then(Weak::upgrade))
                    .is_some_and(|temporary| temporary.allows(run))
            })),
        );
        let access = profile.clone();
        let life = slot.clone();
        let event_life = slot.clone();
        let artifact_temporary = temporary_slot.clone();
        let outcomes = OutcomeStore::new(
                storage.module_writer("UND").map_err(|_| unavailable())?,
                storage.read_view(),
                sources.clone(),
                episodes.clone(),
                memory.clone(),
                profile.identity().owner,
                Arc::new(move |command| {
                    crate::cleanup_scope::permits(access.identity().profile)
                        || (access.memory_allowed(Stage::QueryDisplay)
                            || match command.proposal.use_scope {
                                UseScope::RunOnly { run_id } => artifact_temporary
                                    .lock()
                                    .ok()
                                    .and_then(|t| t.as_ref().and_then(Weak::upgrade))
                                    .is_some_and(|t| t.allows(run_id)),
                                UseScope::LongTerm => false,
                            })
                            && access.policy().cache_stamp().is_ok_and(|s| {
                                command.epochs == s.epochs
                                    && life
                                        .lock()
                                        .ok()
                                        .and_then(|v| v.as_ref().and_then(Weak::upgrade))
                                        .is_some_and(|l| s.epochs.deletion == l.deletion_epoch())
                            })
                }),
                proof.authority(),
                Arc::new(now),
            )
            .with_project_reviews(reviews)
            .with_event_read_gate(Arc::new(move |event| {
                event_life
                    .lock()
                    .ok()
                    .and_then(|value| value.as_ref().and_then(Weak::upgrade))
                    .is_some_and(|deletion| deletion.allows_migrated_event(event))
            }));
        let recovered_reads = scope_read.clone();
        let outcomes = Arc::new(if let Some(work) = profile.published_work() {
            outcomes.with_published_recovery(work.events.clone(), Arc::new(move |epochs| {
                recovered_reads(&UseScope::LongTerm, epochs)
            }))
        } else {
            outcomes
        });
        let index_authority = crate::desktop_import_index::ImportIndexAuthority::new();
        let task_admission = crate::desktop_task_admission::TaskAdmission::new();
        let task_gate = task_admission.clone();
        let speaker_admission = Arc::new(crate::speaker_feedback::SpeakerAdmission::default());
        let speaker_gate = speaker_admission.clone();
        let semantic_admission = crate::desktop_semantic_admission::SemanticAdmission::new();
        let semantic_generation = semantic_admission.clone();
        let semantic_index = semantic_admission.clone();
        let semantic_read = scope_read.clone();
        let index_gate = index_authority.clone();
        let preparation_examples = crate::preparation_example::authority(sources.clone(), outcomes.clone(), proof.clone());
        let report_authority = scope_read.clone();
        let report_profile = profile.clone();
        let report_stop = controls.signal.clone();
        let capture_link_authority = scope_read.clone();
        let capture_link_profile = profile.clone();
        let capture_link_stop = controls.signal.clone();
        let modules = crate::desktop_modules::cold_modules(
            &profile,
            sources,
            memory.clone(),
            episodes,
            outcomes.clone(),
            authority,
            crate::desktop_modules::ProducerAccess {
                procedures: preparation_examples,
                report_write: Arc::new(move |_, scope, epochs| {
                    !report_stop.load(std::sync::atomic::Ordering::Acquire)
                        && report_profile.memory_allowed(Stage::Persist)
                        && report_authority(scope, epochs)
                }),
                retrieval: crate::desktop_modules::RetrievalAccess {
                    read: scope_read.clone(),
                    index: Arc::new(move |r| index_gate.allows(r)),
                },
                tasks: Arc::new(move |batch| task_gate.allows(batch)),
                capture_links: Arc::new(move |operation| {
                    matches!(operation.action, memoweave_ingestion::canonical_links::CanonicalAction::AutoLink { .. })
                        && operation.use_scope == UseScope::LongTerm
                        && !capture_link_stop.load(std::sync::atomic::Ordering::Acquire)
                        && capture_link_profile.memory_allowed(Stage::Persist)
                        && capture_link_authority(&operation.use_scope, &operation.processing_epochs)
                }),
                speaker_correction: Arc::new(move |command| speaker_gate.allows(command)),
                voice_admission: voice_admission.clone(),
                semantic: crate::desktop_modules::SemanticAccess {
                    generation: Arc::new(move |p| semantic_generation.generation(p)),
                    index: Arc::new(move |r| semantic_index.document(r)),
                    search: Arc::new(move |q| {
                        semantic_read(&q.query.use_scope, &q.processing_epochs)
                            && semantic_read(
                                q.operation_use_scope.as_ref().unwrap_or(&q.query.use_scope),
                                &q.processing_epochs,
                            )
                            && semantic_read(
                                q.input_use_scope.as_ref().unwrap_or(&q.query.use_scope),
                                &q.processing_epochs,
                            )
                    }),
                },
            },
        )
        .map_err(|_| unavailable())?;
        let cleanup_book = approvals.clone();
        let cleanup_life = slot.clone();
        let cleanup: LifecycleAuthority = Arc::new(move |c| {
            cleanup_book.allows(c)
                && cleanup_life
                    .lock()
                    .ok()
                    .and_then(|s| s.as_ref().and_then(Weak::upgrade))
                    .is_some_and(|l| l.permits_cleanup(c))
        });
        let registered = modules
            .register_for_profile(
                {
                    let approvals = approvals.clone();
                    Arc::new(move |c| approvals.allows(c))
                },
                profile.identity().profile,
                cleanup,
            )
            .map_err(|_| unavailable())?;
        let approval = approvals.clone();
        let cancel = works.clone();
        let context = modules.context.clone();
        let semantic = modules.semantic.clone();
        let context_packages = context_slot.clone();
        let restricted_audio = audio_slot.clone();
        let restricted_screen = screen_slot.clone();
        let lifecycle = Arc::new(
            DeletionCoordinator::new(
                storage.module_writer("LIF").map_err(|_| unavailable())?,
                storage.read_view(),
                registered.registry.clone(),
                Arc::new(move |p, s| approval.approves_preview(p, s)),
                Arc::new(move |c| {
                    let fail = || DomainError {
                        code: ErrorCode::Internal,
                        message_key: "root.lifecycle.work_still_stopping".into(),
                        retryable: true,
                        trace_id: c.operation_id,
                        field: None,
                    };
                    let audio = restricted_audio
                        .lock()
                        .map_err(|_| fail())?
                        .as_ref()
                        .and_then(Weak::upgrade);
                    if let Some(audio) = &audio {
                        audio.restrict();
                    }
                    let screen = restricted_screen
                        .lock()
                        .map_err(|_| fail())?
                        .as_ref()
                        .and_then(Weak::upgrade);
                    if let Some(screen) = &screen {
                        screen.restrict();
                    }
                    cancel
                        .cancel_all_and_wait(Duration::from_millis(500))
                        .map_err(|_| fail())?;
                    if audio.is_some_and(|a| !a.quiescent()) {
                        return Err(fail());
                    }
                    if screen.is_some_and(|s| !s.quiescent()) {
                        return Err(fail());
                    }
                    context.invalidate_all().map_err(|_| fail())?;
                    semantic.invalidate_vector_cache().map_err(|_| fail())?;
                    if let Some(builder) = context_packages
                        .lock()
                        .map_err(|_| fail())?
                        .as_ref()
                        .and_then(Weak::upgrade)
                    {
                        builder.invalidate().map_err(|_| fail())?;
                    }
                    Ok(())
                }),
            )
            .map_err(|_| unavailable())?,
        );
        *slot.lock().map_err(|_| unavailable())? = Some(Arc::downgrade(&lifecycle));
        let route_profile=Arc::downgrade(&profile);let route_sources=Arc::downgrade(&modules.sources);let route_proofs=proof.clone();
        profile.install_derived_route(Arc::new(move|record,provider|{
            if record.kind!=SourceKind::AgentArtifact||record.use_scope!=UseScope::LongTerm{return false}
            let(Some(profile),Some(sources))=(route_profile.upgrade(),route_sources.upgrade())else{return false};
            if !crate::agent_background::allowed(&profile,provider){return false}
            let Ok(stamp)=profile.policy().cache_stamp()else{return false};
            let Ok(current)=sources.current(&record.source,&record.use_scope)else{return false};
            if current.revision!=record.revision||current.content_sha256!=record.content_sha256{return false}
            route_proofs.allows_derived_route(&current,&sources,&|input|profile.policy().decide(&ScopeQuery{
                stage:Stage::QueryDisplay,resource:input.resource.clone(),purpose:"work_question".into(),use_scope:input.use_scope.clone(),route:DataRoute::External{provider_id:provider.into()},epochs:stamp.epochs.clone()
            },chrono::Utc::now()).is_ok_and(|d|d.allowed))&&profile.policy().cache_is_current(&stamp)
        })).map_err(|_|unavailable())?;
        profile
            .policy()
            .adopt_deletion_epoch(lifecycle.deletion_epoch())
            .map_err(|error| match error {
                memoweave_policy::PolicyError::Conflict => {
                    profile_error(ProfileError::ControlRecoveryRequired)
                }
                _ => unavailable(),
            })?;
        let mut startup_cleanup = std::collections::BTreeSet::new();
        for operation in lifecycle.unfinished_local().map_err(|_| unavailable())? {
            if !lifecycle.resume(operation).is_ok_and(|receipt| receipt.local_complete) {
                startup_cleanup.insert(operation);
            }
        }
        if !startup_cleanup.is_empty() {
            works.suspend().map_err(|_| unavailable())?;
        }
        let pi_hybrid = crate::desktop_context::hybrid(&profile, &modules, scope_read.clone());
        let quick_hybrid = pi_hybrid.clone();
        let context_builder = crate::desktop_context::builder(&profile, &modules, scope_read.clone());
        *context_slot.lock().map_err(|_| unavailable())? = Some(Arc::downgrade(&context_builder));
        let packages = context_builder.clone();
        let lexical = modules.lexical.clone();
        let semantic = modules.semantic.clone();
        let cleanup_episodes=modules.episodes.clone();let cleanup_outcomes=modules.outcomes.clone();let cleanup_proofs=proof.clone();
        let temporary = crate::temporary_runs::TemporaryRuns::new_with_derived(
            profile.clone(),
            modules.sources.clone(),
            modules.canonical.clone(),
            works.clone(),
            Some(Arc::new(move |run| {
                packages.end_run(run).is_ok()
                    && lexical.end_run(run).is_ok()
                    && semantic.end_run(run).is_ok()
            })),
            crate::temporary_runs::DerivedCleanup {und:Arc::new(move|run|cleanup_outcomes.end_run(run).is_ok()&&cleanup_episodes.end_run(run).is_ok()),proofs:Arc::new(move|run|cleanup_proofs.end_run(run).is_ok())},
        )
        .map_err(|_| unavailable())?;
        *temporary_slot.lock().map_err(|_| unavailable())? = Some(Arc::downgrade(&temporary));
        let phone_decoder = client.clone();
        let voice_decoder = client.clone();
        let imports = crate::desktop_imports::DesktopImports::new(
            profile.clone(),
            modules.sources.clone(),
            works.clone(),
            client,
            monitor,
            temporary.clone(),
            crate::desktop_import_index::ImportIndexPort {
                index: modules.lexical.clone(),
                authority: index_authority.clone(),
            },
        )?;
        *import_slot.lock().map_err(|_| unavailable())? = Some(Arc::downgrade(&imports));
        let import_activities = crate::desktop_import_activity::ImportActivities::new(
            profile.clone(),
            imports.clone(),
            modules.sources.clone(),
        );
        let authority = profile.clone();
        let life = lifecycle.clone();
        let event_authority: crate::event_details::DetailAuthority = Arc::new(move || {
            let stamp = authority.policy().cache_stamp().ok();
            let memory_seq = authority.storage().memory_seq().ok();
            TimelineAuthority {
                scope: UseScope::LongTerm,
                epochs: stamp.as_ref().map_or(
                    Epochs {
                        policy: 0,
                        deletion: 0,
                    },
                    |stamp| stamp.epochs.clone(),
                ),
                now: now(),
                memory_seq: memory_seq.unwrap_or(0),
                allowed: memory_seq.is_some()
                    && authority.memory_allowed(Stage::QueryDisplay)
                    && stamp.is_some_and(|stamp| stamp.epochs.deletion == life.deletion_epoch()),
            }
        });
        let kb = crate::kb_store::KbStore::new(profile.clone())?;
        let composite_timeline = crate::kb_store::CompositeNativeTimelineSource::new(
            import_activities.clone(),
            kb.clone(),
        );
        let timeline = Arc::new(
            TimelineService::new(outcomes.clone(), "Asia/Shanghai", event_authority.clone())
                .map_err(|_| unavailable())?
                .with_native_activity(composite_timeline),
        );
        let scan_scope = scope_read.clone();
        let report_scope = scope_read.clone();
        let scan_profile = profile.clone();
        let report_engine = memoweave_reporting::ReportEngine::new(
            Arc::new(memoweave_retrieval::period_scan::PeriodScanner::new(
                outcomes.clone(),
                memory.clone(),
                Arc::new(move |input| scan_scope(&input.query.use_scope, &input.epochs)),
                Arc::new(move || scan_profile.storage().memory_seq().unwrap_or(0)),
            )),
            outcomes.clone(),
            modules.sources.clone(),
            Arc::new(move |input| report_scope(&input.use_scope, &input.epochs)),
        );
        let semantic = crate::desktop_semantic::DesktopSemantic::new(
            profile.clone(),
            &modules,
            works.clone(),
            semantic_admission,
            temporary.clone(),
        )?;
        let auto_semantic = Arc::downgrade(&semantic);
        let kb_semantic = Arc::downgrade(&semantic);
        kb.set_embedder_provider(Arc::new(move || {
            kb_semantic.upgrade().and_then(|s| s.kb_embedder())
        }));
        index_authority.set_on_indexed(Arc::new(move || {
            if let Some(target) = auto_semantic.upgrade() {
                target.schedule_auto_sync();
            }
        }));
        let user_inputs = crate::native_user_input::NativeUserInputs::new(
            profile.clone(),
            modules.sources.clone(),
            works.clone(),
            user_input_admission.clone(),
        );
        let mut details = crate::event_details::EventDetailService::new(
            modules.sources.clone(),
            memory.clone(),
            outcomes,
            modules.episodes.clone(),
            event_authority,
        );
        details.identities = Some(modules.identities.clone());
        details.tasks = Some(modules.tasks.clone());
        details.kb = Some(kb.clone());
        details.speaker_review = true;
        let event_details = Arc::new(details);
        let speaker_scope = scope_read.clone();
        let speaker_profile = profile.clone();
        let speaker_stop = controls.signal.clone();
        let speaker_write: crate::desktop_modules::ScopeRead = Arc::new(move |scope, epochs| {
            !speaker_stop.load(std::sync::atomic::Ordering::Acquire)
                && speaker_profile.memory_allowed(Stage::Persist)
                && speaker_scope(scope, epochs)
        });
        let speaker_feedback = crate::speaker_feedback::RootSpeakerFeedbackService::new(
            event_details.clone(),
            user_inputs.clone(),
            works.clone(),
            speaker_admission,
            speaker_write.clone(),
        );
        let speaker_voice = Arc::new(crate::speaker_voice::SpeakerVoice::new(crate::speaker_voice::VoiceOwners {
            details: event_details.clone(),
            store: modules.enrollment.clone(),
            inputs: user_inputs.clone(),
            works: works.clone(),
            speech: imports.speech.clone(),
            decoder: voice_decoder,
            admission: voice_admission,
            write: speaker_write,
        }));
        let project_feedback = crate::project_feedback::RootProjectFeedbackService::new(
            event_details.clone(),
            profile.identity().device,
            Resource {
                channel: Channel::TextInput,
                id: "project-correction".into(),
            },
        )?
        .with_native_user_inputs(user_inputs.clone(), scope_read.clone());
        let task_edits = Arc::new(Mutex::new(()));
        let task_associations = crate::desktop_task_associations::DesktopTaskAssociations::start(
            profile.clone(), modules.tasks.clone(), works.clone(), scope_read, task_edits.clone(),
        )?;
        let observations = crate::desktop_observations::NativeObservations::new(
            modules.sources.clone(),
            modules.episodes.clone(),
            observation_admission.clone(),
            modules.canonical.clone(),
            task_associations.notifier(),
        );
        imports.set_observations(observations.clone());
        imports.recover_batches()?;
        let perception = crate::perception_policy::PerceptionStore::new(profile.clone())?;
        let perception_coalescer =
            crate::perception_coalescer::PerceptionCoalescer::new(kb.clone(), modules.memory.clone());
        let audio = crate::desktop_audio::DesktopAudio::new(
            profile.clone(),
            modules.sources.clone(),
            imports.speech.clone(),
            crate::desktop_import_index::ImportIndexPort {
                index: modules.lexical.clone(),
                authority: index_authority.clone(),
            },
            works.clone(),
            capture_admission.clone(),
            observations.clone(),
        )?;
        audio.set_speaker_voice(speaker_voice.clone())?;
        *audio_slot.lock().map_err(|_| unavailable())? = Some(Arc::downgrade(&audio));
        let phone_audio = phone_decoder.map(|decoder| crate::desktop_phone_sync::PhoneAudioServices {
            decoder, speech: imports.speech.clone(), observations: observations.clone(), works: works.clone(),
            index: crate::desktop_import_index::ImportIndexPort { index: modules.lexical.clone(), authority: index_authority.clone() },
            speaker_voice: Some(speaker_voice.clone()),
            perception: Some(perception.clone()),
            coalescer: Some(perception_coalescer.clone()),
            activity: Some(audio.activity_tracker()),
        });
        let screen = crate::desktop_screen::DesktopScreen::new(
            profile.clone(),
            modules.sources.clone(),
            imports.clone(),
            crate::desktop_import_index::ImportIndexPort {
                index: modules.lexical.clone(),
                authority: index_authority.clone(),
            },
            works.clone(),
            capture_admission.clone(),
            observations,
        )?;
        *screen_slot.lock().map_err(|_| unavailable())? = Some(Arc::downgrade(&screen));
        let llm = Arc::new(crate::desktop_llm::DesktopLlm::new(&profile, controls.signal.clone()));
        audio.set_perception(perception.clone(), perception_coalescer.clone());
        screen.set_perception(perception.clone(), llm.clone(), perception_coalescer.clone());
        let watcher_root: Arc<std::sync::OnceLock<Weak<DesktopRoot>>> = Arc::new(std::sync::OnceLock::new());
        let watcher_root_cb = watcher_root.clone();
        let watcher_root_meeting = watcher_root.clone();
        let perception_watcher = crate::perception_watcher::PerceptionWatcher::start(
            crate::perception_watcher::WatcherDeps {
                profile: profile.clone(),
                admission: capture_admission.clone(),
                perception: perception.clone(),
                audio: audio.clone(),
                screen: screen.clone(),
                llm: llm.clone(),
                kb: kb.clone(),
                on_change: Arc::new(move || {
                    if let Some(root) = watcher_root_cb.get().and_then(Weak::upgrade) {
                        root.notify_control_state_changed();
                    }
                }),
                on_meeting_ended: Arc::new(move |finished| {
                    if let Some(root) = watcher_root_meeting.get().and_then(Weak::upgrade) {
                        root.record_finished_meeting_summary_if_enabled(finished);
                    }
                }),
            },
        );
        let onboarding = profile.protected_document("onboarding.aead", "UIW-onboarding-v1").ok()
            .and_then(|document| crate::desktop_onboarding::OnboardingStore::open(document).ok());
        let agent_choice = profile
            .protected_document("agent-selection.aead", "MDL-agent-selection-v1")
            .ok()
            .and_then(|d| {
                memoweave_model_gateway::agent_selection::AgentSelectionStore::open(d).ok()
            })
            .map(Arc::new);
        let work = crate::desktop_work::DesktopWork::new(
            profile.clone(),
            &modules,
            works.clone(),
            task_admission,
            llm.clone(),
            agent_choice.clone(),
        )?;
        let mut center = memoweave_notifications::Center::new(200).map_err(|_| unavailable())?;
        center.load_acks(Self::load_notification_acks(&profile));
        let notifications = Arc::new(Mutex::new(center));
        imports.speech.observe(notifications.clone());
        let event_imports=import_activities.clone();
        let event_outcomes=modules.outcomes.clone();
        let event_sources=modules.sources.clone();
        let event_profile=profile.clone();
        let related=memoweave_retrieval::related_content::RelatedContentReader::new(modules.sources.clone(),modules.memory.clone(),modules.tasks.clone());
        let query_services=Arc::new(crate::pi_query::PiQueryServices{
            tasks:modules.tasks.clone(),
            outcomes:modules.outcomes.clone(),
            methods:modules.methods.clone(),
            related:related.clone(),
            profile:profile.clone(),llm:llm.clone(),sources:modules.sources.clone(),memory:modules.memory.clone(),hybrid:pi_hybrid,semantic:semantic.clone(),projects:context_builder.clone(),
            events:Arc::new(move|id|{
                if let Some(bound)=event_imports.context_binding(id)?{return Ok(bound)}
                let epochs=event_profile.policy().cache_stamp().map_err(|_|unavailable())?.epochs;
                let event=event_outcomes.event(id,&UseScope::LongTerm,&epochs).map_err(|_|unavailable())?;
                let mut references=vec![];
                for r in event.supporting_evidence(){let source=event_sources.current(&r.source,&UseScope::LongTerm).map_err(|_|unavailable())?;if !references.iter().any(|(s,_)|s==&r.source){references.push((r.source.clone(),source.display_name));}}
                Ok(crate::pi_query::BoundEvent{id,version:serde_json::to_string(&event.current_token()).map_err(|_|unavailable())?,label:"工作事件".into(),work_event:true,sources:references})
            }),
        });
        let copy_publisher=crate::native_copy_publication::NativeCopyPublisher::new(profile.clone(),crate::native_copy_publication::NativeCopyServices {registrar:crate::artifact_registration::ArtifactRegistrationServices {sources:modules.sources.clone(),memory:modules.memory.clone(),episodes:modules.episodes.clone(),outcomes:modules.outcomes.clone(),tasks:None,proofs:proof.clone()},admission:artifact_admission,temporary:temporary.clone(),works:works.clone()});
        let pi = crate::desktop_pi::DesktopPi::new(
            profile.clone(),
            llm.clone(),
            crate::desktop_pi::PiInputServices {sources:modules.sources.clone(),imports:imports.clone(),query:query_services,publisher:Some(copy_publisher.clone())},
            works.clone(),
            agent_choice.clone(),
            notifications.clone(),
        );
        pi.set_kb(kb.clone());
        pi.set_perception(perception.clone());
        let import_analysis = crate::desktop_import_analysis::DesktopImportAnalysis::start(
            profile.clone(),
            imports.clone(),
            work.clone(),
            notifications.clone(),
        )?;
        let import_memory = crate::desktop_import_memory::DesktopImportMemory::start(
            crate::imported_memory::OrganizationServices {
                profile: profile.clone(),
                llm: llm.clone(),
                sources: modules.sources.clone(),
                memory: modules.memory.clone(),
                works: works.clone(),
                episodes: Some(modules.episodes.clone()),
                outcomes: Some(modules.outcomes.clone()),
                observation_admission: Some(observation_admission.clone()),
                proofs: Some(proof.clone()),
            },
            imports.clone(),
            pi.clone(),
            agent_choice.clone(),
            notifications.clone(),
        )?;
        pi.configure_processing(crate::processing_imports::ProcessingImports::new(profile.clone(),llm.clone(),imports.clone(),modules.sources.clone(),Arc::downgrade(&import_memory),related))?;
        let notice_health = crate::desktop_notice_health::NoticeHealth::start(
            crate::desktop_notice_health::HealthServices {
                audio: Arc::downgrade(&audio),
                screen: Arc::downgrade(&screen),
                imports: Arc::downgrade(&imports),
                work: Arc::downgrade(&work),
                semantic: Arc::downgrade(&semantic),
                profile: Arc::downgrade(&profile),
            },
            notifications.clone(),
        )?;
        let reminders=crate::desktop_reminders::DesktopReminders::start(profile.clone(),modules.tasks.clone(),notifications.clone(),task_edits.clone()).ok();
        let managed_backups = profile.open_managed_backups().ok().map(Arc::new);
        if let Some(backups) = &managed_backups {
            data_control::resume_backup_invalidations(backups, &lifecycle, profile.retention());
        }
        let text_expiry = crate::desktop_text_expiry::DesktopTextExpiry::start(
            profile.clone(),
            crate::desktop_text_expiry::TextExpiryProviders {
                sources: modules.sources.clone(), retrieval: registered.retrieval.clone(),
                memory: modules.memory.clone(), understanding: registered.understanding.clone(),
                tasks: modules.tasks.clone(), reports: modules.reports.clone(),
                procedures: registered.procedures.clone(),
                identity: registered.identity.clone(), execution: registered.execution.clone(),
            },
            managed_backups.clone(),
        )?;
        let phone_sync = crate::desktop_phone_sync::DesktopPhoneSync::open(
            profile.clone(), lifecycle.clone(), controls.clone(), modules.sources.clone(),
            capture_admission.clone(), phone_audio, modules.tasks.clone(),
        )?.with_timeline(
            modules.sources.clone(), timeline.clone(), modules.outcomes.clone(), import_activities.clone(),
        );
        phone_sync.set_perception(perception.clone());
        let codex_workspace = Arc::new(Mutex::new(Self::load_codex_workspace(&profile)));
        let discovery = Arc::new(crate::desktop_discovery::DesktopDiscovery::with_profile(&profile));
        let root = Arc::new(Self {
            controls,
            startup_cleanup: Mutex::new(startup_cleanup),
            phone_sync,
            control_commands:Mutex::new(()),
            capture_commands:Mutex::new(()),
            capture_control:Mutex::new(capture_control::CapturePause::default()),
            capture_admission,
            copy_publisher,
            saved_proofs:proof.clone(),
            managed_backups,
            data_controls:Mutex::new(data_control::DataControls::default()),
            text_expiry,
            task_associations,
            reminders,
            onboarding,
            llm,
            pi,
            agent_choice,
            agent_switch: Mutex::new(()),
            batch_staging: crate::native_batch::BatchStaging::new()?,
            notifications,
            notice_health,
            import_analysis,
            import_memory,
            proof,
            observation_admission,
            profile,
            reader: TimelineDesktopAdapter {
                timeline,
                initial_event,
                mode: AdapterMode::Local,
            },
            lifecycle,
            modules,
            registered,
            works,
            approvals,
            drops:crate::native_drop::NativeDrops::new(imports.clone()),
            imports,
            index_authority,
            import_activities,
            kb,
            perception,
            perception_coalescer,
            perception_watcher,
            event_details,
            project_feedback,
            speaker_feedback,
            speaker_voice,
            work,
            semantic,
            hybrid: quick_hybrid,
            user_inputs,
            audio,
            screen,
            task_reviews: Mutex::new(std::collections::BTreeMap::new()),
            task_edits,
            method_edits: Mutex::new(()),
            method_extraction: Mutex::new(()),
            report_engine,
            report_edits: Mutex::new(()),
            graph_media: Mutex::new(std::collections::BTreeMap::new()),
            temporary,
            context_builder,
            chat: Mutex::new(None),
            codex_workspace,
            agent: Mutex::new(None),
            agent_configuration: Mutex::new("not_configured"),
            agent_state_signal: Arc::new((Mutex::new(0), std::sync::Condvar::new())),
            agent_state_changed: Arc::new(Mutex::new(None)),
            control_state_changed: Mutex::new(None),
            chat_stream_event: Arc::new(Mutex::new(None)),
            mobile_command: Arc::new(Mutex::new(None)),
            topics_changed: Mutex::new(None),
            workspace_navigate: Mutex::new(None),
            audio_level: Mutex::new(None),
            audio_activity: Mutex::new(None),
            shortcuts_changed: Mutex::new(None),
            hydration_progress: Arc::new(Mutex::new(RuntimeHydrationProgress::default())),
            hydration_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            verified_update: Mutex::new(None),
            ergonomics: Arc::new(crate::system_ergonomics::SystemErgonomicsStore::open(
                directory,
            )),
            ui_preferences: Arc::new(crate::ui_preferences::UiPreferencesStore::open(directory)),
            local_mcp: Arc::new(crate::local_mcp_server::LocalMcpManager::open(directory)),
            self_weak: std::sync::OnceLock::new(),
            remote_backup_scheduler: Mutex::new(None),
            work_briefing_scheduler: Mutex::new(None),
            kb_weave: Arc::new(crate::kb_weave::KbWeaveManager::new()),
            kb_undo: Mutex::new(crate::kb_undo::KbUndoStack::default()),
            folder_organizer: crate::folder_organizer::FolderOrganizerState::default(),
            chat_sessions_lock: Mutex::new(()),
            people_meta_lock: Mutex::new(()),
            #[cfg(test)]
            test_external_readonly: Mutex::new(None),
            discovery,
        });
        let _ = watcher_root.set(Arc::downgrade(&root));
        let _ = root.self_weak.set(Arc::downgrade(&root));
        let _ = root.kb.reconcile_stale_running_weave_runs();
        root.pi.set_app_control_root(Arc::downgrade(&root));
        root.local_mcp.start_if_enabled(&root, Arc::downgrade(&root));
        if let Ok(mut sched) = root.remote_backup_scheduler.lock() {
            *sched = Some(crate::backup_recovery::RemoteBackupScheduler::start(
                Arc::downgrade(&root),
            ));
        }
        if let Ok(mut bsched) = root.work_briefing_scheduler.lock() {
            *bsched = Some(crate::work_briefings::WorkBriefingScheduler::start(
                Arc::downgrade(&root),
            ));
        }
        root.phone_sync
            .set_mobile_companion(mobile_companion::provider(Arc::downgrade(&root)));
        root.controls.finish_open();
        if !root.startup_cleanup_pending() {
            root.phone_sync.try_auto_start();
        }
        root.task_associations.wake();
        {
            let weak_audio = Arc::downgrade(&root.audio);
            root.imports.speech.register_on_ready(Box::new(move || {
                if let Some(audio) = weak_audio.upgrade() {
                    audio.try_auto_arm_proactive();
                }
            }));
        }
        Ok(root)
    }
}
