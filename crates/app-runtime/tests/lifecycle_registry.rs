#![cfg(windows)]
//! Nine actual owners on SQLCipher. Authority/occurrences are authored controls;
//! inference and business extraction are deliberately unavailable in this graph.
#[path = "../../memory/tests/common/mod.rs"]
mod fixture;
use memoweave_app_runtime::{
    artifact_registration::SavedProofRegistry, lifecycle_registry::*, work_registry::*,
};
use memoweave_domain::{ports::*, *};
use memoweave_execution::*;
use memoweave_identity::{enrollment::*, revisions::*};
use memoweave_ingestion::*;
use memoweave_lifecycle::*;
use memoweave_memory::*;
use memoweave_policy::UseScope;
use memoweave_procedures::*;
use memoweave_reporting::*;
use memoweave_retrieval::{semantic::SemanticIndex, *};
use memoweave_storage::*;
use memoweave_tasks::TaskRepository;
use memoweave_understanding::{context::*, outcomes::OutcomeStore, work_threads::EpisodeStore};
use std::{
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
type LifeSlot = Arc<Mutex<Option<Weak<DeletionCoordinator>>>>;
fn epochs(slot: &LifeSlot) -> Epochs {
    Epochs {
        policy: 1,
        deletion: slot
            .lock()
            .unwrap()
            .as_ref()
            .and_then(Weak::upgrade)
            .map_or(1, |l| l.deletion_epoch()),
    }
}
fn now() -> TimeMark {
    TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
struct Graph {
    _dir: tempfile::TempDir,
    db: Storage,
    modules: LifecycleModules,
    registered: RegisteredLifecycle,
    life: Arc<DeletionCoordinator>,
    slot: LifeSlot,
    grant: GrantId,
    works: Arc<RootWorkRegistry>,
}
impl Graph {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(231), [231; 32]);
        let db = Storage::open(
            dir.path().join("main.db"),
            key.database_key().unwrap(),
            &memoweave_app_runtime::schema::registry().unwrap(),
        )
        .unwrap();
        let slot: LifeSlot = Arc::new(Mutex::new(None));
        let grant = GrantId::new();
        let actual = slot.clone();
        let authority: LifecycleAuthority = Arc::new(move |c| {
            c.scope.grant_id == grant
                && (c.scope.epochs == epochs(&actual)
                    || actual
                        .lock()
                        .unwrap()
                        .as_ref()
                        .and_then(Weak::upgrade)
                        .is_some_and(|l| l.permits_cleanup(c)))
        });
        let access = slot.clone();
        let binary = slot.clone();
        let blobs = Arc::new(BlobStore::new(dir.path().join("blobs"), &key).unwrap());
        let sources = Arc::new(
            SourceStore::new(
                db.module_writer("ING").unwrap(),
                db.read_view(),
                blobs.clone(),
                Arc::new(move |r, _| {
                    access
                        .lock()
                        .unwrap()
                        .as_ref()
                        .and_then(Weak::upgrade)
                        .is_none_or(|l| l.allows_source(&r.source))
                }),
            )
            .with_binary_access_gate(Arc::new(move |r| {
                binary
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(Weak::upgrade)
                    .is_none_or(|l| l.allows_binary(&r.source))
            })),
        );
        let memory = Arc::new(
            MemoryRepository::new(
                db.module_writer("MEM").unwrap(),
                db.read_view(),
                sources.clone(),
                Arc::new(|_| true),
            )
            .unwrap()
            .with_lifecycle_authority(authority.clone()),
        );
        let identities = Arc::new(
            IdentityStore::new(
                db.module_writer("IDN").unwrap(),
                db.read_view(),
                IdentityServices {
                    sources: sources.clone(),
                    people: memory.clone(),
                    read: Arc::new(|_, _, _| true),
                    observations: Arc::new(|_| false),
                    corrections: Arc::new(|_| false),
                    lifecycle: authority.clone(),
                },
            )
            .unwrap(),
        );
        let enrollment = Arc::new(
            EnrollmentStore::open_metadata(
                db.module_writer("IDN").unwrap(),
                db.read_view(),
                EnrollmentMetadataServices {
                    sources: sources.clone(),
                    people: memory.clone(),
                    blobs,
                    access: Arc::new(|_, _| true),
                    jobs: Arc::new(|_| false),
                },
            )
            .unwrap()
            .with_voice_lifecycle_gate(authority.clone()),
        );
        let episodes = Arc::new(EpisodeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(|_| false),
        ));
        let proof = SavedProofRegistry::open(
            key.protected_document(dir.path().join("proofs.aead"), "actual-registry-test")
                .unwrap(),
        )
        .unwrap();
        let outcomes = Arc::new(OutcomeStore::new(
            db.module_writer("UND").unwrap(),
            db.read_view(),
            sources.clone(),
            episodes.clone(),
            memory.clone(),
            EntityId::new(),
            Arc::new(|_| false),
            proof.authority(),
            Arc::new(now),
        ));
        let boot = BootId::new();
        let context = Arc::new(ContextTracker::new(
            sources.clone(),
            memory.clone(),
            Arc::new(move || ContextInstant {
                boot,
                monotonic_ms: 1,
                wall: now(),
            }),
            Arc::new(|_| false),
            Arc::new(|_| false),
        ));
        let index_epoch = slot.clone();
        let lexical = Arc::new(FulltextIndex::new(
            db.module_writer("RET").unwrap(),
            db.read_view(),
            sources.clone(),
            memory.clone(),
            Arc::new(move |r| r.processing_epochs == epochs(&index_epoch)),
            Arc::new(|_| true),
        ));
        let semantic = Arc::new(SemanticIndex::new(
            db.module_writer("RET").unwrap(),
            db.read_view(),
            sources.clone(),
            memory.clone(),
            Arc::new(|_| false),
            Arc::new(|_| false),
            Arc::new(|_| false),
        ));
        let canonical = Arc::new(canonical_links::CanonicalLinks::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            sources.clone(),
            duplicates::DuplicateDetector::new(sources.clone(), Arc::new(|_| false)),
            Arc::new(|_| false),
        ));
        let tasks = Arc::new(TaskRepository::new(
            db.module_writer("TSK").unwrap(),
            db.read_view(),
            sources.clone(),
            memory.clone(),
            canonical.clone(),
            Arc::new(|_| false),
        ));
        let reports = Arc::new(
            ReportRepository::new(
                db.module_writer("RPT").unwrap(),
                db.read_view(),
                sources.clone(),
                Arc::new(|_, _, _| true),
            )
            .unwrap()
            .with_lifecycle_authority(authority.clone()),
        );
        let execution = Arc::new(
            ExecutionRuntime::open_metadata(
                db.module_writer("EXE").unwrap(),
                db.read_view(),
                Arc::new(now),
                Arc::new(|_| {}),
            )
            .unwrap(),
        );
        let artifacts = Arc::new(ArtifactStore::new(
            db.module_writer("EXE").unwrap(),
            db.read_view(),
            Arc::new(now),
        ));
        let examples = Arc::new(ExampleRepository::new(
            db.module_writer("PRC").unwrap(),
            db.read_view(),
            sources.clone(),
            Arc::new(|_| Err(ProcedureError::Unavailable)),
            Arc::new(|_| false),
            Arc::new(now),
        ));
        let methods = Arc::new(MethodRepository::new(
            db.module_writer("PRC").unwrap(),
            db.read_view(),
            examples.clone(),
            sources.clone(),
            Arc::new(|_, _, _| false),
            Arc::new(now),
        ));
        let modules = LifecycleModules {
            sources,
            canonical,
            memory,
            identities,
            enrollment,
            episodes,
            outcomes,
            context,
            lexical,
            semantic,
            tasks,
            reports,
            execution,
            artifacts,
            examples,
            methods,
        };
        let registered = modules.register(authority).unwrap();
        let works = RootWorkRegistry::new(4).unwrap();
        let cancel = works.clone();
        let context = modules.context.clone();
        let semantic = modules.semantic.clone();
        let life = Arc::new(
            DeletionCoordinator::new(
                db.module_writer("LIF").unwrap(),
                db.read_view(),
                registered.registry.clone(),
                Arc::new(move |p, s| {
                    s.grant_id == grant && p.targets.iter().all(|r| s.allowed_sources.contains(r))
                }),
                Arc::new(move |c| {
                    let error = || DomainError {
                        code: ErrorCode::Internal,
                        message_key: "actual-registry-invalidation".into(),
                        retryable: true,
                        trace_id: c.operation_id,
                        field: None,
                    };
                    cancel
                        .cancel_all_and_wait(Duration::from_secs(1))
                        .map_err(|_| error())?;
                    context.invalidate_all().map_err(|_| error())?;
                    semantic.invalidate_vector_cache().map_err(|_| error())?;
                    Ok(())
                }),
            )
            .unwrap(),
        );
        *slot.lock().unwrap() = Some(Arc::downgrade(&life));
        Self {
            _dir: dir,
            db,
            modules,
            registered,
            life,
            slot,
            grant,
            works,
        }
    }
    fn index(&self, text: &str, key: &str) -> EvidenceRef {
        let r = fixture::source(&self.modules.sources, text, 12, UseScope::LongTerm);
        self.modules
            .lexical
            .upsert(IndexRequest {
                operation: RunId::new(),
                document_key: key.into(),
                reference: r.clone(),
                project: None,
                catalog_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs(&self.slot),
            })
            .unwrap();
        r
    }
    fn command(&self, refs: &[EvidenceRef], action: LifecycleAction) -> LifecycleCommand {
        LifecycleCommand {
            operation_id: RunId::new(),
            action,
            scope: AccessScope {
                grant_id: self.grant,
                epochs: epochs(&self.slot),
                allowed_sources: refs.iter().map(|r| r.source.clone()).collect(),
                purpose: "explicit-root-registry-control".into(),
            },
            targets: refs.iter().map(|r| r.source.clone()).collect(),
            artifacts: LifecycleArtifacts::AllArtifacts,
        }
    }
}
#[test]
fn all_nine_actual_cold_owners_register_without_models_and_lif_deletes_the_selected_source() {
    let g = Graph::new();
    let a = g.index("受控A：预算仍待核对", "a");
    let b = g.index("独立B：备份仍待核对", "b");
    let modules = g
        .registered
        .registry
        .participants()
        .map(|p| p.module_id())
        .collect::<Vec<_>>();
    assert_eq!(
        modules,
        vec![
            "EXE", "IDN", "ING", "MEM", "PRC", "RET", "RPT", "TSK", "UND"
        ]
    );
    assert_eq!(
        g.modules.execution.probe().unwrap().status,
        ProbeStatus::Unavailable
    );
    let identity = g.modules.sources.lifecycle_identity(&a.source).unwrap();
    let inventory = ScopeInventory {
        revision: g.db.memory_seq().unwrap(),
        epochs: epochs(&g.slot),
        sources: vec![SourceMembership {
            source: a.source.clone(),
            use_scope: Some(identity.use_scope),
            canonical_group: identity.canonical_group,
            event_ids: vec![],
        }],
        copies: vec![],
    };
    let preview = inventory
        .preview(
            RunId::new(),
            LifecycleSelector::OneSource {
                source: a.source.clone(),
            },
        )
        .unwrap();
    let approval = AccessScope {
        grant_id: g.grant,
        epochs: preview.epochs.clone(),
        allowed_sources: preview.targets.clone(),
        purpose: "explicit-root-registry-control".into(),
    };
    let result = g.life.begin(&inventory, &preview, &approval).unwrap();
    assert!(result.local_complete, "{:?}", result.pending_modules);
    assert_eq!(result.receipts.len(), 9);
    assert!(result.runtime_invalidated);
    assert_eq!(g.works.active_count().unwrap(), 0);
    assert!(g.modules.sources.resolve(&a, &UseScope::LongTerm).is_err());
    assert!(g.modules.sources.resolve(&b, &UseScope::LongTerm).is_ok());
    let docs: i64 =
        g.db.read_view()
            .query(|c| {
                c.query_row("SELECT COUNT(*) FROM ret_search_documents", [], |r| {
                    r.get(0)
                })
            })
            .unwrap();
    assert_eq!(docs, 1);
    let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(231), [231; 32]);
    let policy = Arc::new(
        memoweave_policy::PolicyService::open(
            g.db.module_writer("POL").unwrap(),
            g.db.read_view(),
            key.protected_document(
                g._dir.path().join("policy.aead"),
                "actual-root-policy-lifecycle",
            )
            .unwrap(),
        )
        .unwrap(),
    );
    let old = policy.cache_stamp().unwrap();
    assert_eq!(old.epochs.deletion, 1);
    let current = policy
        .adopt_deletion_epoch(g.life.deletion_epoch())
        .unwrap();
    assert_eq!(current.deletion, result.applied_epochs.deletion);
    assert!(!policy.cache_is_current(&old));
    assert!(policy.snapshot().unwrap().grants.is_empty());
    let p = policy.clone();
    let life = g.life.clone();
    let book = memoweave_app_runtime::lifecycle_authority::RootLifecycleAuthority::new(
        Arc::new(move || p.cache_stamp().ok().map(|s| s.epochs)),
        Arc::new(move |c| life.permits_cleanup(c)),
    );
    let stored = LifecycleCommand {
        operation_id: result.operation_id,
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: g.grant,
            epochs: result.applied_epochs.clone(),
            allowed_sources: preview.targets.clone(),
            purpose: "lifecycle-confirmed-user-intent".into(),
        },
        targets: preview.targets.clone(),
        artifacts: preview.artifacts.clone(),
    };
    assert!(book.allows(&stored));
    policy
        .replace_grants(current.policy, vec![], "unrelated-policy-change")
        .unwrap();
    assert!(book.allows(&stored));
    let mut forged = stored;
    forged.scope.grant_id = GrantId::new();
    assert!(!book.allows(&forged));
    assert_eq!(
        g.modules
            .sources
            .current(&b.source, &UseScope::LongTerm)
            .unwrap()
            .epochs
            .deletion,
        1
    );
    println!(
        "ROOT_REGISTRY actual_owners=9 inference_models=0 codex_ready=false native_sqlcipher=true actual_source_and_fts_cleanup=true independent_source_kept=true current_grant_fixture=true all_modules_nonempty_claim=false"
    );
}
#[test]
fn all_module_portable_collection_is_read_only_after_und_preparation_and_omits_indexes_bio_and_authority()
 {
    let g = Graph::new();
    let a = g.index("受控可迁移A", "a");
    let b = g.index("受控可迁移B", "b");
    let c = g.command(&[a, b], LifecycleAction::Export);
    g.registered.understanding.prepare_export(&c).unwrap();
    let seq = g.db.memory_seq().unwrap();
    let ports = g
        .registered
        .registry
        .participants()
        .cloned()
        .collect::<Vec<_>>();
    let grant = g.grant;
    let plan = export::ExportPlan::collect(
        c,
        &ports,
        seq,
        vec![],
        now(),
        Arc::new(move |c| c.scope.grant_id == grant),
    )
    .unwrap();
    assert_eq!(g.db.memory_seq().unwrap(), seq);
    assert_eq!(plan.manifest().objects.len(), 4);
    assert!(plan.manifest().objects.iter().all(|r| r.module_id == "ING"));
}
#[test]
fn an_actual_owner_without_lifecycle_authority_prevents_full_type_registration_without_writes() {
    let mut g = Graph::new();
    g.modules.memory = Arc::new(
        MemoryRepository::new(
            g.db.module_writer("MEM").unwrap(),
            g.db.read_view(),
            g.modules.sources.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let seq = g.db.memory_seq().unwrap();
    assert!(matches!(
        g.modules.register(Arc::new(|_| true)),
        Err(LifecycleError::Unsupported)
    ));
    assert_eq!(g.db.memory_seq().unwrap(), seq);
}
