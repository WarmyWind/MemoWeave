mod common;
use memoweave_domain::*;
use memoweave_execution::*;
use std::{
    collections::BTreeSet,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

fn driver() -> CodexBridge {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    CodexBridge::new(CodexBridgeConfig {
        python: root.join(".venv/Scripts/python.exe"),
        bridge: root.join("evals/faults/fake_codex_bridge.py"),
        backend: common::descriptor(),
        configuration_sha256: "a".repeat(64),
        timeout: Duration::from_secs(1),
    })
    .unwrap()
}
#[test]
fn invalid_json_oversize_empty_draft_unapproved_citations_and_unsolicited_ack_are_unknown() {
    let driver = driver();
    let allowed = BTreeSet::from(["S1".into()]);
    for case in [
        "bad_json",
        "oversize",
        "empty_report",
        "unapproved_source",
        "ack_without_start",
    ] {
        let reply = driver.invoke(case, &allowed, RunId::new(), &|| true, &|_| {});
        assert!(matches!(reply.output, DriverOutput::Unknown), "{case}");
        assert!(!reply.control.stop_acknowledged);
    }
}
#[test]
fn a_gate_rejection_is_confirmed_not_sent_and_only_a_valid_terminal_ack_is_stopped() {
    let driver = driver();
    let allowed = BTreeSet::from(["S1".into()]);
    let reply = driver.invoke("valid", &allowed, RunId::new(), &|| false, &|_| {});
    assert!(matches!(reply.output, DriverOutput::NotSent));
    assert!(reply.control.confirmed_not_sent);
    for (mode, ack) in [("cancel_ack", true), ("cancel_no_ack", false)] {
        let permitted = AtomicBool::new(true);
        let reply = driver.invoke(
            mode,
            &allowed,
            RunId::new(),
            &|| permitted.load(Ordering::Acquire),
            &|phase| {
                if phase == DriverPhase::TurnStarted {
                    permitted.store(false, Ordering::Release)
                }
            },
        );
        assert_eq!(reply.control.stop_acknowledged, ack);
        if ack {
            assert!(matches!(reply.output, DriverOutput::Stopped));
        } else {
            assert!(matches!(reply.output, DriverOutput::Unknown));
        }
    }
}
#[test]
fn valid_draft_returns_only_the_current_package_and_registered_sources() {
    let driver = driver();
    let package = RunId::new();
    let reply = driver.invoke(
        "valid",
        &BTreeSet::from(["S1".into()]),
        package,
        &|| true,
        &|_| {},
    );
    let DriverOutput::Draft(draft) = reply.output else {
        panic!("expected authored fixture draft")
    };
    assert_eq!(draft.input_package, package);
    assert!(reply.control.turn_completed);
    draft.ast.validate().unwrap();
}
