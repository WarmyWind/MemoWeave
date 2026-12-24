#[path = "../../memory/tests/common/mod.rs"]
mod common;
use memoweave_domain::*;
use memoweave_ingestion::{duplicates::CaptureOrigin, *};
use memoweave_memory::MemoryRepository;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::Storage;
use memoweave_understanding::{context::*, deixis::*, *};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};

struct Setup {
    db: Storage,
    sources: Arc<SourceStore>,
    tracker: ContextTracker,
    clock: Arc<Mutex<ContextInstant>>,
    allowed: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    reads: Arc<AtomicUsize>,
    budget: Arc<AtomicUsize>,
}
impl Setup {
    fn new(path: &std::path::Path) -> Self {
        let allowed = Arc::new(AtomicBool::new(true));
        let (db, sources, memory) = common::setup(path, allowed.clone());
        let memory: Arc<MemoryRepository> = Arc::new(memory);
        let clock = Arc::new(Mutex::new(ContextInstant {
            boot: BootId::new(),
            monotonic_ms: 1000,
            wall: common::at(13),
        }));
        let generation = Arc::new(AtomicU64::new(1));
        let reads = Arc::new(AtomicUsize::new(0));
        let budget = Arc::new(AtomicUsize::new(usize::MAX));
        let c = clock.clone();
        let a = allowed.clone();
        let a2 = allowed.clone();
        let g2 = generation.clone();
        let r = reads.clone();
        let b = budget.clone();
        let tracker = ContextTracker::new(
            sources.clone(),
            memory,
            Arc::new(move || c.lock().unwrap().clone()),
            Arc::new(move |_| a.load(Ordering::SeqCst)),
            Arc::new(move |q| {
                a2.load(Ordering::SeqCst)
                    && q.foreground_generation == g2.load(Ordering::SeqCst)
                    && r.fetch_add(1, Ordering::SeqCst) < b.load(Ordering::SeqCst)
            }),
        );
        Self {
            db,
            sources,
            tracker,
            clock,
            allowed,
            generation,
            reads,
            budget,
        }
    }
    fn update(&self, scope: UseScope) -> ContextUpdate {
        let reference = common::source(
            &self.sources,
            "当前窗口显示灯塔预算草稿。",
            13,
            scope.clone(),
        );
        ContextUpdate {
            operation: RunId::new(),
            session: RunId::new(),
            expected: None,
            foreground_generation: self.generation.load(Ordering::SeqCst),
            captured: self.clock.lock().unwrap().clone(),
            project: None,
            task: None,
            object: Some(ObjectBinding::Visible {
                label: "预算.docx".into(),
                window_resource: Resource {
                    channel: Channel::Window,
                    id: "native-window-fixture".into(),
                },
                evidence: reference.clone(),
            }),
            goal: Some("核对本次预算".into()),
            evidence: vec![reference],
            unknowns: vec!["尚未绑定文件对象".into()],
            origin: CaptureOrigin::Original,
            use_scope: scope,
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
        }
    }
    fn read(update: &ContextUpdate) -> ContextRead {
        ContextRead {
            session: update.session,
            foreground_generation: update.foreground_generation,
            use_scope: update.use_scope.clone(),
            epochs: update.epochs.clone(),
        }
    }
    fn advance(&self, ms: u64) {
        let mut clock = self.clock.lock().unwrap();
        clock.monotonic_ms += ms;
        clock.wall.utc += chrono::Duration::milliseconds(ms as i64);
    }
}
fn bound(reference: &EvidenceRef, id: EntityId) -> ObjectBinding {
    ObjectBinding::Bound {
        object_id: id,
        file_resource: Resource {
            channel: Channel::File,
            id: format!("granted-object:{id}"),
        },
        version: RevisionRef {
            entity_id: id,
            revision_id: RevisionId::new(),
            number: 1,
        },
        evidence: reference.clone(),
    }
}
fn candidate(
    s: &Setup,
    update: &ContextUpdate,
    binding: ObjectBinding,
    tier: CandidateTier,
) -> DeixisCandidate {
    DeixisCandidate {
        binding,
        tier,
        seen: s.clock.lock().unwrap().clone(),
        evidence: update.evidence.clone(),
        origin: CaptureOrigin::Original,
        use_scope: update.use_scope.clone(),
        epochs: update.epochs.clone(),
    }
}
fn gate() -> DeixisGate {
    Arc::new(|_, _| true)
}

#[test]
fn current_visible_object_and_bound_file_remain_distinct_and_updates_use_cas() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let mut update = s.update(UseScope::LongTerm);
    let first = s.tracker.replace(update.clone()).unwrap();
    let request = DeixisRequest {
        context: Setup::read(&update),
        kind: DeixisKind::Current,
        candidates: vec![],
    };
    let selected = s.tracker.resolve_deixis(&request, &gate()).unwrap();
    assert!(matches!(
        selected.selected,
        Some(ObjectBinding::Visible { .. })
    ));
    assert!(selected.requires_file_binding);
    assert!(!selected.adds_independent_support);
    update.expected = Some(first.snapshot.revision.clone());
    update.operation = RunId::new();
    update.object = Some(bound(&update.evidence[0], EntityId::new()));
    let second = s.tracker.replace(update.clone()).unwrap();
    assert_eq!(
        second.snapshot.revision.entity_id,
        first.snapshot.revision.entity_id
    );
    assert_eq!(second.snapshot.revision.number, 2);
    let mut stale = update.clone();
    stale.operation = RunId::new();
    assert!(s.tracker.replace(stale).is_err());
    let selected = s.tracker.resolve_deixis(&request, &gate()).unwrap();
    assert!(!selected.requires_file_binding);
    assert!(matches!(
        selected.selected,
        Some(ObjectBinding::Bound { .. })
    ));
    assert_eq!(
        second.snapshot.source_watermarks,
        vec![update.evidence[0].source_revision.clone()]
    );
}

#[test]
fn thirty_second_ttl_window_switch_boot_and_clock_rollback_cannot_revive_an_object() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let update = s.update(UseScope::LongTerm);
    let first = s.tracker.replace(update.clone()).unwrap();
    let mut read = Setup::read(&update);
    s.advance(29_999);
    assert_eq!(
        s.tracker.read(&read).unwrap().unwrap().freshness,
        ContextFreshness::Current
    );
    s.advance(1);
    assert_eq!(
        s.tracker.read(&read).unwrap().unwrap().freshness,
        ContextFreshness::Expired
    );
    let stale = s
        .tracker
        .resolve_deixis(
            &DeixisRequest {
                context: read.clone(),
                kind: DeixisKind::Current,
                candidates: vec![],
            },
            &gate(),
        )
        .unwrap();
    assert!(stale.requires_refresh && stale.selected.is_none());
    s.clock.lock().unwrap().wall = update.captured.wall.clone();
    assert_eq!(
        s.tracker.read(&read).unwrap().unwrap().freshness,
        ContextFreshness::Expired
    );
    s.generation.store(2, Ordering::SeqCst);
    read.foreground_generation = 2;
    assert_eq!(
        s.tracker.read(&read).unwrap().unwrap().freshness,
        ContextFreshness::ForegroundChanged
    );
    assert!(s.tracker.read(&Setup::read(&update)).is_err());
    s.clock.lock().unwrap().boot = BootId::new();
    assert_eq!(
        s.tracker.read(&read).unwrap().unwrap().freshness,
        ContextFreshness::BootChanged
    );
    let mut fresh = update.clone();
    fresh.operation = RunId::new();
    fresh.expected = Some(first.snapshot.revision.clone());
    fresh.foreground_generation = 2;
    fresh.captured = s.clock.lock().unwrap().clone();
    assert_eq!(
        s.tracker.replace(fresh).unwrap().snapshot.revision.number,
        2
    );
}

#[test]
fn recent_competitors_require_only_object_clarification_and_history_is_never_auto_selected() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let update = s.update(UseScope::LongTerm);
    s.tracker.replace(update.clone()).unwrap();
    let one = bound(&update.evidence[0], EntityId::new());
    let two = bound(&update.evidence[0], EntityId::new());
    let mut request = DeixisRequest {
        context: Setup::read(&update),
        kind: DeixisKind::Recent,
        candidates: vec![
            candidate(&s, &update, one.clone(), CandidateTier::RecentThread),
            candidate(&s, &update, two, CandidateTier::RecentThread),
        ],
    };
    let result = s.tracker.resolve_deixis(&request, &gate()).unwrap();
    assert!(result.selected.is_none());
    assert_eq!(result.candidates.len(), 2);
    assert!(result.clarification.unwrap().contains("名称或所属项目"));
    request.candidates.pop();
    let result = s.tracker.resolve_deixis(&request, &gate()).unwrap();
    assert!(result.selected.is_some());
    request.candidates[0].tier = CandidateTier::Historical;
    let result = s.tracker.resolve_deixis(&request, &gate()).unwrap();
    assert!(result.selected.is_none());
    assert_eq!(result.candidates.len(), 1);
    request.candidates[0].tier = CandidateTier::RecentThread;
    request.candidates[0].origin = CaptureOrigin::OwnReplay;
    assert!(
        s.tracker
            .resolve_deixis(&request, &gate())
            .unwrap()
            .selected
            .is_none()
    );
    request.candidates[0].origin = CaptureOrigin::Original;
    s.advance(300_000);
    assert!(
        s.tracker
            .resolve_deixis(&request, &gate())
            .unwrap()
            .selected
            .is_none()
    );
}

#[test]
fn explicit_id_uses_current_permitted_version_and_never_promotes_a_window_title_to_a_file() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let update = s.update(UseScope::LongTerm);
    s.tracker.replace(update.clone()).unwrap();
    let object = EntityId::new();
    let binding = bound(&update.evidence[0], object);
    let mut request = DeixisRequest {
        context: Setup::read(&update),
        kind: DeixisKind::Explicit { object },
        candidates: vec![candidate(&s, &update, binding, CandidateTier::Explicit)],
    };
    assert!(
        s.tracker
            .resolve_deixis(&request, &gate())
            .unwrap()
            .selected
            .is_some()
    );
    let deny: DeixisGate = Arc::new(|_, _| false);
    assert!(
        s.tracker
            .resolve_deixis(&request, &deny)
            .unwrap()
            .selected
            .is_none()
    );
    request.candidates[0].binding = update.object.clone().unwrap();
    assert!(
        s.tracker
            .resolve_deixis(&request, &gate())
            .unwrap()
            .selected
            .is_none()
    );
    request.candidates[0].binding = bound(&update.evidence[0], object);
    if let ObjectBinding::Bound { version, .. } = &mut request.candidates[0].binding {
        version.number = 0;
    }
    assert!(
        s.tracker
            .resolve_deixis(&request, &gate())
            .unwrap()
            .selected
            .is_none()
    );
}

#[test]
fn permission_source_revision_and_last_serialization_gate_prevent_stale_context_handoff() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let update = s.update(UseScope::LongTerm);
    s.tracker.replace(update.clone()).unwrap();
    let read = Setup::read(&update);
    let request = DeixisRequest {
        context: read.clone(),
        kind: DeixisKind::Current,
        candidates: vec![],
    };
    s.reads.store(0, Ordering::SeqCst);
    s.budget.store(5, Ordering::SeqCst);
    assert!(s.tracker.serialized_deixis(&request, &gate()).is_err());
    s.budget.store(usize::MAX, Ordering::SeqCst);
    s.allowed.store(false, Ordering::SeqCst);
    assert!(s.tracker.read(&read).is_err());
    s.allowed.store(true, Ordering::SeqCst);
    let reference = &update.evidence[0];
    let mut view = s
        .sources
        .view(&reference.source, &UseScope::LongTerm)
        .unwrap();
    view.units[0].text = "新版本，旧窗口快照失效。".into();
    s.sources
        .publish_representation(&reference.source, &reference.source_revision, view, false)
        .unwrap();
    assert!(s.tracker.read(&read).is_err());
}

#[test]
fn own_replay_agent_output_and_unknown_origin_do_not_become_new_work_or_independent_support() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    for origin in [
        CaptureOrigin::OwnReplay,
        CaptureOrigin::AgentOutput,
        CaptureOrigin::Unknown,
        CaptureOrigin::Original,
    ] {
        let mut update = s.update(UseScope::LongTerm);
        update.origin = origin;
        let view = s.tracker.replace(update).unwrap();
        assert_eq!(view.may_propose_new_work, origin == CaptureOrigin::Original);
        assert!(!view.adds_independent_support);
    }
}

#[test]
fn temporary_context_replays_without_sql_and_is_removed_at_run_end() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let run = RunId::new();
    let update = s.update(UseScope::RunOnly { run_id: run });
    let read = Setup::read(&update);
    let before = s.db.memory_seq().unwrap();
    let initial = s.tracker.replace(update.clone()).unwrap();
    for _ in 0..10 {
        assert_eq!(
            s.tracker.replace(update.clone()).unwrap().snapshot.revision,
            initial.snapshot.revision
        );
    }
    assert_eq!(s.db.memory_seq().unwrap(), before);
    let mut wrong = read.clone();
    wrong.use_scope = UseScope::LongTerm;
    assert!(s.tracker.read(&wrong).is_err());
    assert_eq!(s.tracker.end_run(run).unwrap(), 1);
    assert!(s.tracker.read(&read).unwrap().is_none());
    assert_eq!(s.db.memory_seq().unwrap(), before);
}
