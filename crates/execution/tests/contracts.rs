use memoweave_domain::*;
use memoweave_execution::*;
use memoweave_policy::{DataRoute, UseScope};
use memoweave_retrieval::*;

mod common;
use common::*;
#[test]
fn installed_harness_is_an_explicit_external_model_route_and_local_only_handoff_is_rejected() {
    let backend = descriptor();
    let mut input = request();
    input.validate(&backend, &now()).unwrap();
    input.scope.route = DataRoute::LocalProcess;
    assert!(matches!(
        input.validate(&backend, &now()),
        Err(ExecutionError::RouteMismatch)
    ));
    let mut false_offline = backend;
    false_offline.data_route = DataRoute::LocalProcess;
    assert!(matches!(
        false_offline.validate(),
        Err(ExecutionError::RouteMismatch)
    ));
}
#[test]
fn expired_context_wrong_scope_and_unmeasured_token_budget_cannot_be_prepared() {
    let backend = descriptor();
    let input = request();
    let mut stale = input.clone();
    stale.context.expires_at = now();
    assert!(stale.validate(&backend, &now()).is_err());
    let mut wrong = input.clone();
    wrong.scope.epochs.policy += 1;
    assert!(wrong.validate(&backend, &now()).is_err());
    let mut unmeasured = input.clone();
    unmeasured.context.token_measure = TokenMeasure::Unknown;
    assert!(unmeasured.validate(&backend, &now()).is_err());
    let mut run = input.clone();
    run.context.use_scope = UseScope::RunOnly { run_id: run.run };
    run.scope.use_scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    assert!(run.validate(&backend, &now()).is_err());
    let mut path = input;
    path.output_stem = "../unexpected".into();
    assert!(path.validate(&backend, &now()).is_err());
}
#[test]
fn unsupported_backends_and_native_capabilities_are_never_guessed_into_support() {
    for name in ["DSH", "Pie Agent", "Claude Code", "OpenCode"] {
        let mut backend = descriptor();
        backend.backend_id = name.into();
        assert!(backend.validate().is_err());
    }
    let mut backend = descriptor();
    backend.capabilities.native_tools = true;
    assert!(backend.validate().is_err());
    let mut value = serde_json::to_value(request()).unwrap();
    value["native_shell_allowed"] = true.into();
    assert!(serde_json::from_value::<ExecutionRequest>(value).is_err());
}
#[test]
#[ignore = "requires real configured Codex probe; run evals/modules/EXE/backend_probe.py first"]
fn actual_probe_modes_decode_the_frozen_backend_contract() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let report: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/execution/backend-probe.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(report["passed"], true);
    let expected = [
        ProbeStatus::Ready,
        ProbeStatus::MissingAuthentication,
        ProbeStatus::IncompatibleProtocol,
        ProbeStatus::MissingExecutable,
    ];
    for (row, status) in report["cases"].as_array().unwrap().iter().zip(expected) {
        let result: BackendProbe = serde_json::from_value(row["result"]["probe"].clone()).unwrap();
        result.validate().unwrap();
        assert_eq!(result.status, status);
        if let Some(backend) = result.backend {
            backend.validate().unwrap();
        }
    }
}
