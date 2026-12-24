use memoweave_agent_host::*;
use memoweave_domain::*;
use memoweave_policy::{Channel, Resource, session_permissions::*};
use serde_json::json;
use std::{
    collections::BTreeSet,
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn resource() -> Resource {
    Resource {
        channel: Channel::OutputDirectory,
        id: "native-output-selection".into(),
    }
}
#[test]
fn native_approval_preview_is_exact_and_stale_expired_or_revoked_tickets_reveal_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let b = broker(dir.path().into(), allowed.clone());
    let session = RunId::new();
    b.open_session(
        session,
        BTreeSet::from([resource()]),
        BackendToolControl::CoreMediated,
    )
    .unwrap();
    let body = "explicit full preview body\n".repeat(200);
    let p = b
        .prepare(
            session,
            RunId::new(),
            "write_new_text",
            json!({"name":"review.md","text":body}),
            1,
        )
        .unwrap();
    let details = b.approval_details(session, p.ticket, 2).unwrap();
    assert_eq!(details.preview.as_deref(), Some(body.as_str()));
    assert_eq!(details.parameters_sha256, p.parameters_sha256);
    assert!(b.approval_details(RunId::new(), p.ticket, 2).is_err());
    assert!(b.approval_details(session, p.ticket, 60001).is_err());
    allowed.store(false, Ordering::Release);
    assert!(b.approval_details(session, p.ticket, 3).is_err());
    allowed.store(true, Ordering::Release);
    b.change_mode(session, 1, SessionMode::AutoApprove, true)
        .unwrap();
    assert!(b.approval_details(session, p.ticket, 4).is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
fn broker(path: std::path::PathBuf, allowed: Arc<AtomicBool>) -> Arc<ToolBroker> {
    Arc::new(
        ToolBroker::new(
            vec![ToolRegistration {
                name: "write_new_text".into(),
                description: "Create one new file in an explicitly selected test workspace".into(),
                parameters: ParameterKind::NewTextFile,
                impact: ToolImpact::CreateFile,
                resource: resource(),
                authorize: Arc::new(move |_, _,_phase| allowed.load(Ordering::Acquire)),
                execute: Arc::new(move |args, live| {
                    if !live() {
                        return Err(ToolError::Denied);
                    }
                    let target = path.join(args["name"].as_str().unwrap());
                    let mut file = std::fs::OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .open(&target)
                        .map_err(|_| ToolError::Unavailable)?;
                    if !live() {
                        return Err(ToolError::Denied);
                    }
                    file.write_all(args["text"].as_str().unwrap().as_bytes())
                        .map_err(|_| ToolError::Unavailable)?;
                    file.sync_all().map_err(|_| ToolError::Unavailable)?;
                    Ok(json!({"saved":true}))
                }),
            }],
            Arc::new(|| Some(epochs())),
        )
        .unwrap(),
    )
}

#[test]
fn unavailable_native_backend_has_no_ticket_and_cannot_borrow_a_controlled_session() {
    let dir = tempfile::tempdir().unwrap();
    let b = broker(dir.path().into(), Arc::new(AtomicBool::new(true)));
    let controlled = RunId::new();
    let unsupported = RunId::new();
    b.open_session(
        controlled,
        BTreeSet::from([resource()]),
        BackendToolControl::CoreMediated,
    )
    .unwrap();
    b.open_session(
        unsupported,
        BTreeSet::from([resource()]),
        BackendToolControl::Unavailable,
    )
    .unwrap();
    for mode in [
        SessionMode::RequestApproval,
        SessionMode::AutoApprove,
        SessionMode::FullAccess,
    ] {
        assert_eq!(
            b.change_mode(unsupported, 1, mode, true).unwrap_err(),
            ToolError::Denied
        );
        assert_eq!(
            b.prepare(
                unsupported,
                RunId::new(),
                "write_new_text",
                json!({"name":"denied.md","text":"Never execute on a query-only adapter."}),
                1
            )
            .unwrap_err(),
            ToolError::Denied
        );
    }
    let ticket = b
        .prepare(
            controlled,
            RunId::new(),
            "write_new_text",
            json!({"name":"borrowed.md","text":"Never borrow another session's approval."}),
            2,
        )
        .unwrap();
    assert!(ticket.needs_approval);
    assert_eq!(
        b.confirm(unsupported, ticket.ticket, 3).unwrap_err(),
        ToolError::Denied
    );
    assert_eq!(
        b.execute(unsupported, ticket.ticket, 4, &|| false)
            .unwrap_err(),
        ToolError::Denied
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    let allowed = b
        .prepare(
            controlled,
            RunId::new(),
            "write_new_text",
            json!({"name":"controlled.md","text":"Explicit controlled native file."}),
            5,
        )
        .unwrap();
    b.confirm(controlled, allowed.ticket, 6).unwrap();
    b.execute(controlled, allowed.ticket, 7, &|| false).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("controlled.md")).unwrap(),
        "Explicit controlled native file."
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn unavailable_backend_cannot_invoke_even_a_registered_read_callback() {
    use std::sync::atomic::AtomicU32;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("marker.txt");
    std::fs::write(&file, "Explicit read callback control.").unwrap();
    let reads = Arc::new(AtomicU32::new(0));
    let calls = reads.clone();
    let b = ToolBroker::new(
        vec![ToolRegistration {
            name: "read_marker".into(),
            description: "Read one exact native-controlled marker file.".into(),
            parameters: ParameterKind::Structured {
                schema: json!({"type":"object","properties":{},"additionalProperties":false}),
                validate: Arc::new(|v| v.as_object().is_some_and(|o| o.is_empty())),
            },
            impact: ToolImpact::Read,
            resource: resource(),
            authorize: Arc::new(|_, _,_phase| true),
            execute: Arc::new(move |_, live| {
                if !live() {
                    return Err(ToolError::Denied);
                };
                calls.fetch_add(1, Ordering::AcqRel);
                std::fs::read_to_string(&file)
                    .map(|text| json!({"text":text}))
                    .map_err(|_| ToolError::Unavailable)
            }),
        }],
        Arc::new(|| Some(epochs())),
    )
    .unwrap();
    let controlled = RunId::new();
    let unsupported = RunId::new();
    b.open_session(
        controlled,
        BTreeSet::from([resource()]),
        BackendToolControl::CoreMediated,
    )
    .unwrap();
    b.open_session(
        unsupported,
        BTreeSet::from([resource()]),
        BackendToolControl::Unavailable,
    )
    .unwrap();
    assert_eq!(
        b.prepare(unsupported, RunId::new(), "read_marker", json!({}), 1)
            .unwrap_err(),
        ToolError::Denied
    );
    assert_eq!(reads.load(Ordering::Acquire), 0);
    let prepared = b
        .prepare(controlled, RunId::new(), "read_marker", json!({}), 2)
        .unwrap();
    assert!(!prepared.needs_approval);
    assert_eq!(
        b.execute(controlled, prepared.ticket, 3, &|| false)
            .unwrap()["text"],
        "Explicit read callback control."
    );
    assert_eq!(reads.load(Ordering::Acquire), 1);
}

#[test]
fn real_file_write_requires_explicit_approval_and_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let broker = broker(dir.path().into(), Arc::new(AtomicBool::new(true)));
    let session = RunId::new();
    broker
        .open_session(
            session,
            BTreeSet::from([resource()]),
            BackendToolControl::CoreMediated,
        )
        .unwrap();
    let prepared = broker
        .prepare(
            session,
            RunId::new(),
            "write_new_text",
            json!({"name":"draft.md","text":"actual controlled work draft"}),
            1,
        )
        .unwrap();
    assert!(prepared.needs_approval);
    assert!(!dir.path().join("draft.md").exists());
    broker.confirm(session, prepared.ticket, 2).unwrap();
    broker
        .execute(session, prepared.ticket, 3, &|| false)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("draft.md")).unwrap(),
        "actual controlled work draft"
    );
    assert_eq!(
        broker
            .execute(session, prepared.ticket, 4, &|| false)
            .unwrap_err(),
        ToolError::Stale
    );
    let again = broker
        .prepare(
            session,
            RunId::new(),
            "write_new_text",
            json!({"name":"draft.md","text":"must not replace"}),
            5,
        )
        .unwrap();
    broker.confirm(session, again.ticket, 6).unwrap();
    assert!(broker.execute(session, again.ticket, 7, &|| false).is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("draft.md")).unwrap(),
        "actual controlled work draft"
    );
}

#[test]
fn an_executed_call_cannot_be_prepared_again_with_another_output_name() {
    let dir = tempfile::tempdir().unwrap();
    let b = broker(dir.path().into(), Arc::new(AtomicBool::new(true)));
    let session = RunId::new();
    b.open_session(
        session,
        BTreeSet::from([resource()]),
        BackendToolControl::CoreMediated,
    )
    .unwrap();
    b.change_mode(session, 1, SessionMode::FullAccess, true)
        .unwrap();
    let call = RunId::new();
    let first = b
        .prepare(
            session,
            call,
            "write_new_text",
            json!({"name":"first.md","text":"Exactly one native operation."}),
            1,
        )
        .unwrap();
    assert!(!first.needs_approval);
    b.execute(session, first.ticket, 2, &|| false).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("first.md")).unwrap(),
        "Exactly one native operation."
    );
    assert!(
        b.prepare(
            session,
            call,
            "write_new_text",
            json!({"name":"second.md","text":"Never replay an executed call under a new name."}),
            3
        )
        .is_err()
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_callback_that_committed_then_failed_cannot_be_dispatched_twice() {
    use std::sync::atomic::AtomicU32;
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().to_path_buf();
    let executions = Arc::new(AtomicU32::new(0));
    let count = executions.clone();
    let b = ToolBroker::new(
        vec![ToolRegistration {
            name: "uncertain_write".into(),
            description: "Explicit commit-then-error control.".into(),
            parameters: ParameterKind::NewTextFile,
            impact: ToolImpact::CreateFile,
            resource: resource(),
            authorize: Arc::new(|_, _,_phase| true),
            execute: Arc::new(move |args, live| {
                use std::io::Write;
                if !live() {
                    return Err(ToolError::Denied);
                }
                let mut file = std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(folder.join(args["name"].as_str().unwrap()))
                    .map_err(|_| ToolError::Unavailable)?;
                file.write_all(args["text"].as_str().unwrap().as_bytes())
                    .map_err(|_| ToolError::Unavailable)?;
                file.sync_all().map_err(|_| ToolError::Unavailable)?;
                count.fetch_add(1, Ordering::AcqRel);
                Err(ToolError::Unavailable)
            }),
        }],
        Arc::new(|| Some(epochs())),
    )
    .unwrap();
    let session = RunId::new();
    b.open_session(
        session,
        BTreeSet::from([resource()]),
        BackendToolControl::CoreMediated,
    )
    .unwrap();
    b.change_mode(session, 1, SessionMode::FullAccess, true)
        .unwrap();
    let call = RunId::new();
    let pending = b
        .prepare(
            session,
            call,
            "uncertain_write",
            json!({"name":"committed.md","text":"Actual bytes exist despite the reported error."}),
            1,
        )
        .unwrap();
    assert_eq!(
        b.execute(session, pending.ticket, 2, &|| false)
            .unwrap_err(),
        ToolError::Unavailable
    );
    assert!(b.prepare(session,call,"uncertain_write",json!({"name":"replayed.md","text":"Never infer absence of side effects from an error."}),3).is_err());
    assert_eq!(executions.load(Ordering::Acquire), 1);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("committed.md")).unwrap(),
        "Actual bytes exist despite the reported error."
    );
}

#[test]
fn model_cannot_pick_tool_impact_scope_or_approval_and_paths_cannot_escape() {
    let dir = tempfile::tempdir().unwrap();
    let b = broker(dir.path().into(), Arc::new(AtomicBool::new(true)));
    let session = RunId::new();
    b.open_session(
        session,
        BTreeSet::from([resource()]),
        BackendToolControl::CoreMediated,
    )
    .unwrap();
    for name in [
        "../escape.txt",
        "C:\\escape.txt",
        "file.txt:side",
        "a/b.md",
        "CON",
        "nul.txt",
        "COM1.md",
        "LPT².txt",
        "trailing.",
    ] {
        assert_eq!(
            b.prepare(
                session,
                RunId::new(),
                "write_new_text",
                json!({"name":name,"text":"no"}),
                1
            )
            .unwrap_err(),
            ToolError::Invalid
        );
    }
    assert!(
        b.prepare(
            session,
            RunId::new(),
            "write_new_text",
            json!({"name":"a.md","text":"no","approved":true}),
            1
        )
        .is_err()
    );
    assert_eq!(
        b.prepare(
            session,
            RunId::new(),
            "shell",
            json!({"command":"arbitrary"}),
            1
        )
        .unwrap_err(),
        ToolError::Denied
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn changing_mode_invalidates_approval_and_auto_mode_only_changes_approval_requirement() {
    let dir = tempfile::tempdir().unwrap();
    let b = broker(dir.path().into(), Arc::new(AtomicBool::new(true)));
    let s = RunId::new();
    b.open_session(
        s,
        BTreeSet::from([resource()]),
        BackendToolControl::CoreMediated,
    )
    .unwrap();
    let old = b
        .prepare(
            s,
            RunId::new(),
            "write_new_text",
            json!({"name":"old.txt","text":"no"}),
            1,
        )
        .unwrap();
    b.confirm(s, old.ticket, 2).unwrap();
    b.change_mode(s, 1, SessionMode::AutoApprove, true).unwrap();
    assert_eq!(
        b.execute(s, old.ticket, 3, &|| false).unwrap_err(),
        ToolError::Stale
    );
    let fresh = b
        .prepare(
            s,
            RunId::new(),
            "write_new_text",
            json!({"name":"fresh.txt","text":"new"}),
            4,
        )
        .unwrap();
    assert!(!fresh.needs_approval);
    b.execute(s, fresh.ticket, 5, &|| false).unwrap();
    assert!(dir.path().join("fresh.txt").exists());
    assert!(!dir.path().join("old.txt").exists());
    assert_eq!(
        b.change_mode(s, 2, SessionMode::FullAccess, false)
            .unwrap_err(),
        ToolError::Denied
    );
}

#[test]
fn revoke_cancel_and_closed_session_reject_without_real_side_effects() {
    let dir = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let b = broker(dir.path().into(), allowed.clone());
    let s = RunId::new();
    b.open_session(
        s,
        BTreeSet::from([resource()]),
        BackendToolControl::CoreMediated,
    )
    .unwrap();
    b.change_mode(s, 1, SessionMode::FullAccess, true).unwrap();
    let p = b
        .prepare(
            s,
            RunId::new(),
            "write_new_text",
            json!({"name":"revoked.txt","text":"no"}),
            1,
        )
        .unwrap();
    allowed.store(false, Ordering::Release);
    assert_eq!(
        b.execute(s, p.ticket, 2, &|| false).unwrap_err(),
        ToolError::Denied
    );
    allowed.store(true, Ordering::Release);
    let p = b
        .prepare(
            s,
            RunId::new(),
            "write_new_text",
            json!({"name":"cancelled.txt","text":"no"}),
            3,
        )
        .unwrap();
    assert_eq!(
        b.execute(s, p.ticket, 4, &|| true).unwrap_err(),
        ToolError::Denied
    );
    let p = b
        .prepare(
            s,
            RunId::new(),
            "write_new_text",
            json!({"name":"closed.txt","text":"no"}),
            5,
        )
        .unwrap();
    b.close_session(s).unwrap();
    assert_eq!(
        b.execute(s, p.ticket, 6, &|| false).unwrap_err(),
        ToolError::Stale
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn business_owned_schema_rejects_forged_authority_before_authorization_or_execution() {
    use std::sync::atomic::AtomicU32;
    let authorized = Arc::new(AtomicU32::new(0));
    let executed = Arc::new(AtomicU32::new(0));
    let auth = authorized.clone();
    let runs = executed.clone();
    let schema = json!({"type":"object","properties":{"literal":{"type":"string"}},"required":["literal"],"additionalProperties":false});
    let broker = ToolBroker::new(
        vec![ToolRegistration {
            name: "stage_candidate".into(),
            description: "RAM-only business-owned candidate".into(),
            parameters: ParameterKind::Structured {
                schema: schema.clone(),
                validate: Arc::new(|value| {
                    value.as_object().is_some_and(|v| {
                        v.len() == 1
                            && v.get("literal")
                                .and_then(|v| v.as_str())
                                .is_some_and(|s| !s.is_empty())
                    })
                }),
            },
            impact: ToolImpact::Read,
            resource: resource(),
            authorize: Arc::new(move |_, _,_phase| {
                auth.fetch_add(1, Ordering::AcqRel);
                true
            }),
            execute: Arc::new(move |_, live| {
                if !live() {
                    return Err(ToolError::Denied);
                }
                runs.fetch_add(1, Ordering::AcqRel);
                Ok(json!({"saved":false}))
            }),
        }],
        Arc::new(|| Some(epochs())),
    )
    .unwrap();
    assert_eq!(broker.descriptors()[0]["parameters"], schema);
    let session = RunId::new();
    broker
        .open_session(
            session,
            BTreeSet::from([resource()]),
            BackendToolControl::CoreMediated,
        )
        .unwrap();
    for bad in [
        json!({"literal":"source","approved":true}),
        json!({"literal":1}),
        json!({"literal":""}),
        json!({"literal":"x".repeat(65536)}),
    ] {
        assert_eq!(
            broker
                .prepare(session, RunId::new(), "stage_candidate", bad, 1)
                .unwrap_err(),
            ToolError::Invalid
        );
    }
    assert_eq!(authorized.load(Ordering::Acquire), 0);
    assert_eq!(executed.load(Ordering::Acquire), 0);
    let valid = broker
        .prepare(
            session,
            RunId::new(),
            "stage_candidate",
            json!({"literal":"actual quote"}),
            2,
        )
        .unwrap();
    assert!(!valid.needs_approval);
    broker.execute(session, valid.ticket, 3, &|| false).unwrap();
    assert_eq!(executed.load(Ordering::Acquire), 1);
}
