//! Explicit native UI contract profile, never included as the production launcher.
#[cfg(windows)]
#[allow(dead_code, unused_imports)]
#[path = "../tests/artifact_handoff.rs"]
mod fixture;
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use memoweave_app_runtime::event_details::*;
    use memoweave_app_runtime::project_feedback::RootProjectFeedbackService;
    use memoweave_app_runtime::{desktop_adapter::TimelineDesktopAdapter, timeline::*};
    use memoweave_domain::*;
    use memoweave_execution::*;
    use memoweave_policy::UseScope;
    use std::sync::Arc;
    let root = std::env::current_dir()?;
    let base = root.join(".local");
    let folder = base.join(format!("native-timeline-fixture-{}", RunId::new()));
    std::fs::create_dir(&folder)?;
    let setup = fixture::Setup::new(&folder, false);
    let delivered = setup.deliver(&[
        (OutputFormat::Markdown, RunId::new()),
        (OutputFormat::Docx, RunId::new()),
    ])?;
    if delivered.registered.len() != 2 {
        return Err("fixture registration incomplete".into());
    }
    let current = TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339("2026-11-14T02:00:00Z")?.to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    };
    let reader = setup.db.read_view();
    let authority: DetailAuthority = Arc::new(move || TimelineAuthority {
        scope: UseScope::LongTerm,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        now: current.clone(),
        memory_seq: reader
            .query(|c| {
                c.query_row(
                    "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
                    [],
                    |r| r.get::<_, i64>(0),
                )
            })
            .unwrap() as u64,
        allowed: true,
    });
    let timeline = Arc::new(TimelineService::new(
        setup.registrar.services.outcomes.clone(),
        "Asia/Shanghai",
        authority.clone(),
    )?);
    let details = Arc::new(EventDetailService::new(
        setup.registrar.services.sources.clone(),
        setup.registrar.services.memory.clone(),
        setup.registrar.services.outcomes.clone(),
        setup.registrar.services.episodes.clone(),
        authority,
    ));
    for name in ["界面验证项目甲", "界面验证项目乙"] {
        setup.registrar.services.memory.create_entity(
            memoweave_memory::Entity {
                id: EntityId::new(),
                kind: memoweave_memory::EntityKind::Project,
                name: name.into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            Epochs {
                policy: 1,
                deletion: 1,
            },
        )?;
    }
    let project_feedback = Some(Arc::new(RootProjectFeedbackService::new(
        details.clone(),
        DeviceId::new(),
        memoweave_policy::Resource {
            channel: memoweave_policy::Channel::TextInput,
            id: "explicit-native-ui-project-feedback-contract".into(),
        },
    )?));
    std::fs::write(
        folder.join("fixture.json"),
        serde_json::to_vec_pretty(
            &serde_json::json!({"scope":"Native UI contract fixture: real SQLCipher/ING/UND/EXE ports, authored UTC clock and draft, no actual capture or model inference. Not the production launcher.","registered":delivered.registered}),
        )?,
    )?;
    println!("NATIVE_TIMELINE_FIXTURE profile={}", folder.display());
    let core: Arc<dyn memoweave_desktop::DesktopCore> = Arc::new(EventDesktopAdapter {
        details,
        project_feedback,
        timeline: Arc::new(TimelineDesktopAdapter {
            timeline,
            initial_event: Some(delivered.registered[0].saved_work_event),
            mode: memoweave_desktop::AdapterMode::Demo,
        }),
    });
    let core = if std::env::var("MEMOWEAVE_NATIVE_CHAT_EVAL").as_deref() == Ok("1") {
        let chat = fixture::context_egress_cases::public_chat_fixture(&setup, &folder);
        Arc::new(memoweave_app_runtime::chat::ChatDesktopAdapter {
            inner: core,
            chat: chat.chat,
        }) as Arc<dyn memoweave_desktop::DesktopCore>
    } else {
        core
    };
    memoweave_desktop_host::run(core);
    drop(setup);
    Ok(())
}
#[cfg(not(windows))]
fn main() {}
