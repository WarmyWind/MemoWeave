//! FX-PROC through the actual desktop Root, Pi/Codex login, ING and NTFS.
use super::*;
use memoweave_domain::{EntityId, Epochs, TimeMark, TimeRange};
use memoweave_ingestion::{SourceStore, importers::ImportWorkerClient};
use memoweave_memory::{Entity, EntityKind, MemoryRepository};
use memoweave_model_gateway::llm_settings::LlmProvider;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const REUSE: &str = "这次按以前方式准备";
const SEED_METHOD: &str = "阶段资料准备测试方法";
const PROJECTS: [&str; 3] = ["仿真窗口项目", "仿真设置项目", "仿真显示项目"];

struct Fixture {
    project_index: usize,
    month: u8,
    file: &'static str,
    expected_quote: &'static str,
    leaf: &'static str,
}

const HISTORY: [Fixture; 2] = [
    Fixture {
        project_index: 0,
        month: 9,
        file: "FancyZones-DCR.md",
        expected_quote: "ZoneSet",
        leaf: "fx-proc-september.md",
    },
    Fixture {
        project_index: 1,
        month: 10,
        file: "settings-search.md",
        expected_quote: "SettingsCard",
        leaf: "fx-proc-october.md",
    },
];
const NEW: Fixture = Fixture {
    project_index: 2,
    month: 11,
    file: "power-display-adaptive-brightness.md",
    expected_quote: "IlluminanceInLux",
    leaf: "fx-proc-november.md",
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileDecision {
    Reject,
    ApproveInUnregisteredDirectory,
    Approve,
}

fn epochs(root: &DesktopRoot) -> Epochs {
    root.profile().policy().cache_stamp().unwrap().epochs
}

fn configured_model(root: &DesktopRoot) -> u64 {
    let DesktopView::LlmSettings {
        settings,
        runtime_ready,
        ..
    } = ask(root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("expected model settings")
    };
    assert!(runtime_ready);
    let choice = settings.choice.unwrap();
    assert_eq!(choice.provider, LlmProvider::OpenaiCompatible);
    assert!(!choice.model.is_empty());
    settings.revision
}

fn session(view: DesktopView) -> BuiltinSession {
    let DesktopView::BuiltinSession { session } = view else {
        panic!("expected native session")
    };
    session
}

fn wait(
    root: &DesktopRoot,
    id: RunId,
    condition: impl Fn(&BuiltinSession) -> bool,
) -> BuiltinSession {
    let started = Instant::now();
    let mut last = String::new();
    loop {
        match ask(root, DesktopAction::GetBuiltinSession { session: id }) {
            Ok(view) => {
                let current = session(view);
                if condition(&current) {
                    return current;
                }
                last = format!(
                    "busy={} turns={} documents={} artifacts={} approval={} last_turn_state={:?}",
                    current.busy,
                    current.turns.len(),
                    current.documents.len(),
                    current.artifacts.len(),
                    current.approval.is_some(),
                    current.turns.last().map(|turn| turn.state.as_str())
                );
            }
            Err(error) if error.code == "builtin_context_changed" => {}
            Err(error) => panic!("native session read failed: {error:?}"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(620),
            "native session wait expired, last readable state: {last}"
        );
        std::thread::sleep(Duration::from_millis(80));
    }
}

fn open(root: &DesktopRoot) -> RunId {
    let active = session(ask(root, DesktopAction::OpenBuiltinSession {}).unwrap());
    assert_eq!(active.mode, "request_approval");
    assert!(active.turns.is_empty() && active.artifacts.is_empty());
    active.id
}

fn close(root: &DesktopRoot, id: RunId) {
    ask(root, DesktopAction::CloseBuiltinSession { session: id }).unwrap();
}

fn seed_projects(root: &DesktopRoot) -> [EntityId; 3] {
    let profile = root.profile();
    let db = profile.storage();
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(profile.blobs().unwrap()),
        Arc::new(|_, _| false),
    ));
    let memory = MemoryRepository::new(
        db.module_writer("MEM").unwrap(),
        db.read_view(),
        sources,
        Arc::new(|_| true),
    )
    .unwrap();
    PROJECTS.map(|name| {
        let id = EntityId::new();
        memory
            .create_entity(
                Entity {
                    id,
                    kind: EntityKind::Project,
                    name: name.into(),
                    aliases: vec![],
                    scope_project: None,
                    redirected_to: None,
                },
                epochs(root),
            )
            .unwrap();
        let DesktopView::ProjectOptions { options } =
            ask(root, DesktopAction::SearchProjects { name: name.into() }).unwrap()
        else {
            panic!("expected project options")
        };
        assert!(
            options
                .iter()
                .any(|option| option.id == id && option.name == name)
        );
        id
    })
}

fn definition() -> BuiltinMethodDefinition {
    let parameters = [
        ("project", "本次项目", "entity"),
        ("month", "本次月份", "period"),
        ("source_file", "本次原文", "file_reference"),
    ]
    .map(|(key, label, value_type)| BuiltinMethodParameter {
        key: key.into(),
        label: label.into(),
        value_type: value_type.into(),
        required: true,
    })
    .to_vec();
    BuiltinMethodDefinition {
        title: SEED_METHOD.into(),
        purpose: "核对本次资料，生成可审阅草稿".into(),
        project: None,
        audience: None,
        parameters,
        steps: vec![BuiltinMethodStep {
            instruction: "核对本次 ${project}、${month} 与 ${source_file} 后准备草稿。".into(),
            verification: "核对本次项目、月份和原话引用".into(),
        }],
        prerequisites: vec!["本次资料已核对".into()],
        exceptions: vec![BuiltinMethodException {
            condition: "缺少本次指定文件".into(),
            response: "请补充本次原文".into(),
        }],
        versions: vec![],
    }
}

fn save_and_confirm(
    root: &DesktopRoot,
    definition: BuiltinMethodDefinition,
    expected: Option<memoweave_domain::RevisionRef>,
) -> BuiltinMethodEntry {
    let (draft, policy) = changed(
        ask(
            root,
            DesktopAction::SaveBuiltinMethod {
                operation: JobId::new(),
                expected,
                expected_policy: epochs(root).policy,
                definition: Box::new(definition),
            },
        )
        .unwrap(),
    );
    let (confirmed, _) = changed(
        ask(
            root,
            DesktopAction::ReviewBuiltinMethod {
                expected: draft.revision,
                expected_policy: policy,
                review: BuiltinMethodReview::Confirm,
            },
        )
        .unwrap(),
    );
    assert_eq!(confirmed.state, "confirmed");
    confirmed
}

fn attach(root: &DesktopRoot, id: RunId, source: &Path) -> RunId {
    root.native_file_drop(&[source.to_owned()]).unwrap();
    let DesktopView::NativeDrops { snapshot } =
        ask(root, DesktopAction::GetNativeDrops {}).unwrap()
    else {
        panic!("expected native drop")
    };
    let [drop] = snapshot.selections.as_slice() else {
        panic!("expected one owned selection")
    };
    let DesktopView::BuiltinDocumentSelected {
        selection: Some(selection),
        purpose,
        policy_revision,
        model_revision,
        ..
    } = ask(
        root,
        DesktopAction::ClaimBuiltinDrop {
            session: id,
            id: drop.id,
        },
    )
    .unwrap()
    else {
        panic!("expected exact claimed selection")
    };
    assert_eq!(purpose, ImportUse::Background);
    assert_eq!(model_revision, configured_model(root));
    ask(
        root,
        DesktopAction::AdoptBuiltinDocument {
            session: id,
            id: selection.id,
            expected_policy: policy_revision,
            expected_model_revision: model_revision,
            allow_external: true,
        },
    )
    .unwrap();
    let state = wait(root, id, |s| s.documents.len() == 1);
    assert_eq!(
        state.documents[0].name,
        source.file_name().unwrap().to_string_lossy()
    );
    state.documents[0].id
}

fn option(root: &DesktopRoot, id: RunId, expected: &BuiltinMethodEntry) -> BuiltinMethodOption {
    ask(
        root,
        DesktopAction::SendBuiltinMessage {
            session: id,
            text: REUSE.into(),
        },
    )
    .unwrap();
    let lookup = wait(root, id, |s| !s.busy && s.turns.len() == 1);
    assert_eq!(
        lookup.turns[0].state, "completed",
        "{:?}",
        lookup.turns[0].failure
    );
    assert!(lookup.turns[0].query_scope.as_ref().unwrap().read_only);
    assert!(lookup.artifacts.is_empty());
    let selected = lookup
        .method_options
        .into_iter()
        .find(|option| option.title == expected.definition.title)
        .expect("the new session must offer the current confirmed method");
    assert_eq!(selected.revision, expected.revision);
    selected
}

fn period(month: u8) -> TimeRange {
    let at = |month| TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339(&format!("2026-{month:02}-01T00:00:00Z"))
            .unwrap()
            .to_utc(),
        original_timezone: "Etc/UTC".into(),
        uncertainty_ms: 0,
    };
    TimeRange {
        start: at(month),
        end: at(month + 1),
    }
}

fn prepare(
    root: &DesktopRoot,
    id: RunId,
    method: BuiltinMethodOption,
    project: EntityId,
    fixture: &Fixture,
    document: Option<RunId>,
) {
    let mut parameters = vec![BuiltinMethodValue {
        key: "month".into(),
        value: BuiltinMethodValueKind::Period {
            value: period(fixture.month),
        },
    }];
    if let Some(value) = document {
        parameters.push(BuiltinMethodValue {
            key: "source_file".into(),
            value: BuiltinMethodValueKind::Document { value },
        });
    }
    let text = format!(
        "请按选定方法准备软件测试草稿。读取本次选定文件，把含 {} 的一段精确原话作为 '> ' 开头的独立 Markdown 引用行，引用短于 120 字，另标明文件名。用本次输入的项目名与 YYYY-MM 月份放在短草稿前两行。使用 write_markdown 提出新建 {}，等待用户批准再保存。若本次文件缺失，提示补充并停止。",
        fixture.expected_quote, fixture.leaf,
    );
    let check = |condition: BuiltinMethodCondition, confirmed| BuiltinMethodCheck {
        key: condition.key,
        confirmed,
    };
    ask(
        root,
        DesktopAction::SendBuiltinMethod {
            session: id,
            text,
            input: Box::new(BuiltinMethodInput {
                option: method.id,
                project: Some(project),
                audience: None,
                parameters,
                prerequisites: method
                    .prerequisites
                    .into_iter()
                    .map(|c| check(c, document.is_some()))
                    .collect(),
                exceptions: method
                    .exceptions
                    .into_iter()
                    .map(|c| check(c, document.is_none()))
                    .collect(),
                component_versions: Default::default(),
            }),
        },
    )
    .unwrap();
}

fn approval(
    root: &DesktopRoot,
    id: RunId,
    fixture: &Fixture,
    outside: &Path,
    source: &Path,
    decision: FileDecision,
) -> Option<EntityId> {
    let pending = wait(root, id, |s| {
        s.turns.len() == 2 && (s.approval.is_some() || !s.busy)
    });
    let approval = pending
        .approval
        .expect("real Pi preparation must reach native file approval");
    assert_eq!(approval.name, format!("weave-{id}-{}", fixture.leaf));
    assert!(approval.preview.contains(PROJECTS[fixture.project_index]));
    assert!(
        approval
            .preview
            .contains(&format!("2026-{:02}", fixture.month))
    );
    assert!(approval.preview.contains(fixture.expected_quote));
    let original = fs::read_to_string(source).unwrap();
    assert!(
        approval
            .preview
            .lines()
            .filter_map(|line| line.strip_prefix("> "))
            .any(|excerpt| {
                excerpt.contains(fixture.expected_quote)
                    && excerpt.len() > fixture.expected_quote.len()
                    && original.contains(excerpt)
            }),
        "expected an exact quote from the current authorized file"
    );
    if fixture.project_index == 2 {
        assert!(
            PROJECTS[..2]
                .iter()
                .all(|name| !approval.preview.contains(name))
        );
        assert!(!approval.preview.contains("2026-09") && !approval.preview.contains("2026-10"));
    }
    let file = root
        .profile()
        .directory()
        .join("exports")
        .join(&approval.name);
    assert!(!file.exists());
    assert!(outside.read_dir().unwrap().next().is_none());
    let displaced = if decision == FileDecision::ApproveInUnregisteredDirectory {
        let profile = root.profile().directory();
        let exports = profile.join("exports");
        let saved = profile.join("verified-prior-exports");
        assert_eq!(exports.canonicalize().unwrap().parent(), Some(profile));
        assert!(!saved.exists());
        fs::rename(&exports, &saved).unwrap();
        fs::create_dir(&exports).unwrap();
        Some((exports, saved))
    } else {
        None
    };
    ask(
        root,
        DesktopAction::DecideBuiltinTool {
            session: id,
            ticket: approval.ticket,
            approve: decision != FileDecision::Reject,
        },
    )
    .unwrap();
    if displaced.is_some() {
        let reply = wait(root, id, |s| {
            !s.busy
                || s.approval
                    .as_ref()
                    .is_some_and(|retry| retry.ticket != approval.ticket)
        });
        if reply.busy {
            ask(root, DesktopAction::CancelBuiltinSession { session: id, expected: None }).unwrap();
        }
    }
    let output = wait(root, id, |s| !s.busy && s.turns.len() == 2);
    assert!(outside.read_dir().unwrap().next().is_none());
    if let Some((exports, saved)) = displaced {
        assert!(exports.read_dir().unwrap().next().is_none());
        fs::remove_dir(&exports).unwrap();
        fs::rename(saved, exports).unwrap();
    }
    if decision != FileDecision::Approve {
        assert!(output.artifacts.is_empty() && !file.exists());
        return None;
    }
    assert_eq!(
        output.turns[1].state, "completed",
        "{:?}",
        output.turns[1].failure
    );
    assert!(
        output.turns[1]
            .citations
            .iter()
            .any(|citation| citation.label.contains(fixture.file))
    );
    let [artifact] = output.artifacts.as_slice() else {
        panic!("expected one independently verified file")
    };
    let body = fs::read(&file).unwrap();
    assert_eq!(artifact.name, approval.name);
    assert_eq!(artifact.bytes, body.len() as u64);
    assert_eq!(artifact.sha256, format!("{:x}", Sha256::digest(&body)));
    assert_eq!(body, approval.preview.as_bytes());
    assert!(artifact.input_binding_sha256.is_some());
    let proof = artifact.publication.as_ref().expect("saved copy receipt");
    assert_eq!(proof.state, "saved_copy");
    assert!(!proof.temporary);
    assert!(proof.source.is_some());
    proof.work_event
}

fn launch(workspace: &Path, profile: &Path) -> Arc<DesktopRoot> {
    let python = std::env::var_os("MEMOWEAVE_BASE_PYTHON").expect("pinned local Python");
    let parser = Arc::new(ImportWorkerClient::open(workspace, python.into()).unwrap());
    let root = DesktopRoot::open_with_import_runtime(profile, None, Some(parser)).unwrap();
    root.configure_pi_connection_runtime(workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    root
}

fn enable_configured_model(root: &DesktopRoot) {
    ask(
        root,
        DesktopAction::SaveLlmSettings { expected_revision: 1, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap();
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epochs(root).policy,
        },
    )
    .unwrap();
    ask(
        root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: true,
            expected_policy: epochs(root).policy,
            expected_model_revision: configured_model(root),
        },
    )
    .unwrap();
}

#[test]
#[ignore = "Actual default Root, native file-selection ingress, local parser, Codex-authenticated Sol and NTFS"]
fn actual_fx_proc_previews_then_rebinds_and_saves_in_a_new_session() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let documents = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs");
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let outside = directory.path().join("unapproved-directory");
    fs::create_dir(&outside).unwrap();
    let root = launch(&workspace, &profile);
    enable_configured_model(&root);
    let projects = seed_projects(&root);
    let original = save_and_confirm(&root, definition(), None);
    let started = Instant::now();
    let mut examples = Vec::new();
    for fixture in &HISTORY {
        let id = open(&root);
        let document = attach(&root, id, &documents.join(fixture.file));
        let method = option(&root, id, &original);
        prepare(
            &root,
            id,
            method,
            projects[fixture.project_index],
            fixture,
            Some(document),
        );
        let event = approval(
            &root,
            id,
            fixture,
            &outside,
            &documents.join(fixture.file),
            FileDecision::Approve,
        )
        .expect("long-term saved copy event");
        let DesktopView::PreparationExampleRecorded { example } =
            ask(&root, DesktopAction::RecordPreparationExample { event }).unwrap()
        else {
            panic!("expected verified preparation example")
        };
        examples.push(example);
        close(&root, id);
    }
    let id = open(&root);
    let method = option(&root, id, &original);
    prepare(&root, id, method, projects[2], &NEW, None);
    let missing = wait(&root, id, |s| !s.busy && s.turns.len() == 2);
    let blocked = &missing.turns[1];
    assert_eq!(blocked.state, "completed", "{:?}", blocked.failure);
    assert!(
        blocked.query_scope.as_ref().unwrap().read_only && blocked.can_record_preparation_exception
    );
    assert!(missing.artifacts.is_empty() && missing.approval.is_none());
    let DesktopView::PreparationExampleRecorded { example } = ask(
        &root,
        DesktopAction::RecordPreparationException {
            session: id,
            turn: blocked.id,
        },
    )
    .unwrap() else {
        panic!("expected verified missing-file example")
    };
    examples.push(example);
    close(&root, id);

    let DesktopView::PreparationExampleLibrary {
        examples: visible,
        model: Some(model),
        policy_revision,
        ..
    } = ask(&root, DesktopAction::GetPreparationExamples { after: None }).unwrap()
    else {
        panic!("expected authorized instance catalog and configured model")
    };
    assert_eq!(visible.len(), 3);
    assert_eq!(model.name, "gpt-6.1-sol");
    let (candidate, policy) = changed(
        ask(
            &root,
            DesktopAction::ExtractBuiltinMethod {
                input: Box::new(BuiltinMethodExtraction {
                    operation: JobId::new(),
                    examples,
                    purpose: "阶段资料准备".into(),
                    expected_policy: policy_revision,
                    expected_agent: model.agent_revision,
                    expected_model: model.model_revision,
                }),
            },
        )
        .unwrap(),
    );
    assert_eq!(candidate.state, "candidate");
    let evidence = candidate
        .provenance
        .as_ref()
        .expect("literal instance lineage");
    assert!(evidence.steps.iter().all(|step| step.len() == 2));
    assert_eq!(evidence.exceptions[0].len(), 1);
    let (confirmed_candidate, _) = changed(
        ask(
            &root,
            DesktopAction::ReviewBuiltinMethod {
                expected: candidate.revision.clone(),
                expected_policy: policy,
                review: BuiltinMethodReview::Confirm,
            },
        )
        .unwrap(),
    );
    assert_eq!(confirmed_candidate.state, "confirmed");
    let mut reviewed = definition();
    reviewed.title = format!("已核对的{}", candidate.definition.title);
    reviewed.steps.extend(candidate.definition.steps.clone());
    let reusable = save_and_confirm(&root, reviewed, Some(confirmed_candidate.revision));
    drop(root);

    let root = launch(&workspace, &profile);
    let mut runs = Vec::new();
    for decision in [
        FileDecision::Reject,
        FileDecision::ApproveInUnregisteredDirectory,
        FileDecision::Approve,
    ] {
        let id = open(&root);
        let document = attach(&root, id, &documents.join(NEW.file));
        let method = option(&root, id, &reusable);
        prepare(&root, id, method, projects[2], &NEW, Some(document));
        assert_eq!(
            approval(
                &root,
                id,
                &NEW,
                &outside,
                &documents.join(NEW.file),
                decision
            )
            .is_some(),
            decision == FileDecision::Approve
        );
        runs.push(id);
        close(&root, id);
    }
    assert_eq!(
        runs.iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );
    eprintln!(
        "FX_PROC elapsed_ms={} actual_normal=2 actual_missing_file=1 current_month=2026-11 approval_denied_files=0 unregistered_directory_files=0 verified_new_files=1",
        started.elapsed().as_millis()
    );
}

#[test]
#[ignore = "Actual default Root, real Sol saved copy, native project correction and cold re-open"]
fn actual_default_event_detail_uses_retained_user_project_confirmation() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let outside = directory.path().join("unapproved-directory");
    fs::create_dir(&outside).unwrap();
    let root = launch(&workspace, &profile);
    enable_configured_model(&root);
    let projects = seed_projects(&root);
    let method = save_and_confirm(&root, definition(), None);
    let fixture = &HISTORY[1];
    let source = workspace
        .join("data/public/raw/microsoft-PowerToys/doc/specs")
        .join(fixture.file);
    let id = open(&root);
    let attached = attach(&root, id, &source);
    let selected = option(&root, id, &method);
    prepare(&root, id, selected, projects[1], fixture, Some(attached));
    let event = approval(&root, id, fixture, &outside, &source, FileDecision::Approve).unwrap();
    eprintln!("DEFAULT_EVENT_PROJECT complete_stage=saved_copy");
    close(&root, id);

    let detail = |root: &DesktopRoot| {
        let DesktopView::EventDetail { detail } =
            ask(root, DesktopAction::EventDetail { event_id: event }).unwrap()
        else {
            panic!("expected a real saved-copy event")
        };
        detail
    };
    let before = detail(&root);
    assert!(before.review_available);
    assert_eq!(before.id, event);
    assert_eq!(before.stage, "saved_copy");
    let seq = root.profile().storage().memory_seq().unwrap();
    let preview = DesktopAction::PreviewProjectReview {
        event_id: event,
        version: before.version.clone(),
        project: Some(projects[2]),
    };
    let DesktopView::ProjectReviewPreview { token, after, .. } = ask(&root, preview).unwrap()
    else {
        panic!("expected a project preview")
    };
    assert_eq!(after, PROJECTS[2]);
    assert_eq!(root.profile().storage().memory_seq().unwrap(), seq);
    eprintln!("DEFAULT_EVENT_PROJECT complete_stage=read_and_preview");
    let apply = || DesktopAction::ApplyProjectReview { token };
    let confirm_root = root.clone();
    let (sent, received) = std::sync::mpsc::sync_channel(1);
    let confirmation = std::thread::spawn(move || {
        let _ = sent.send(ask(
            &confirm_root,
            DesktopAction::ApplyProjectReview { token },
        ));
    });
    let result = received
        .recv_timeout(Duration::from_secs(15))
        .expect("project confirmation must not block on the storage writer");
    confirmation.join().unwrap();
    let DesktopView::ProjectReviewApplied {
        event_id,
        revision,
        requires_reassessment,
    } = result.unwrap()
    else {
        panic!("expected a committed project correction")
    };
    assert_eq!(event_id, event);
    assert!(requires_reassessment);
    eprintln!("DEFAULT_EVENT_PROJECT complete_stage=apply");
    let DesktopView::ProjectReviewApplied {
        revision: replay, ..
    } = ask(&root, apply()).unwrap()
    else {
        panic!("expected idempotent correction")
    };
    assert_eq!(replay, revision);
    let updated = detail(&root);
    assert_eq!(updated.stage, before.stage);
    assert_eq!(updated.project.as_ref().unwrap().id, projects[2]);
    assert!(
        updated
            .sources
            .iter()
            .any(|source| source.source_kind == "user_correction")
    );
    assert_ne!(updated.version, before.version);
    drop(root);
    let cold = DesktopRoot::open(&profile, None).unwrap();
    let reopened = detail(&cold);
    assert_eq!(reopened.id, event);
    assert_eq!(reopened.project.as_ref().unwrap().id, projects[2]);
    assert_eq!(reopened.version, updated.version);
    eprintln!(
        "DEFAULT_EVENT_PROJECT native_saved_copy=true preview_writes=0 correction_replay=true cold_event_same_id=true user_confirmation_retained=true"
    );
}
