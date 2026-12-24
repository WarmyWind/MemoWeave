//! Explicit consumable-capability contract; actual native controls are tested by OPS.
use memoweave_agent_host::*;
use memoweave_domain::*;
use memoweave_policy::{Channel, Resource, session_permissions::*};
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[test]
fn consumed_capability_returns_receipt_but_never_admits_new_work_and_current_revocation_still_wins()
{
    for revoke_during_dispatch in [false, true] {
        let used = Arc::new(AtomicBool::new(false));
        let allowed = Arc::new(AtomicBool::new(true));
        let count = Arc::new(AtomicUsize::new(0));
        let phases = Arc::new(Mutex::new(vec![]));
        let state = used.clone();
        let permission = allowed.clone();
        let seen = phases.clone();
        let calls = count.clone();
        let dispatch_allowed = allowed.clone();
        let dispatch_used = used.clone();
        let resource = Resource {
            channel: Channel::Window,
            id: "explicit-native-capability-contract".into(),
        };
        let epochs = Epochs {
            policy: 1,
            deletion: 1,
        };
        let broker = ToolBroker::new(
            vec![ToolRegistration {
                name: "consume_control".into(),
                description: "Consume an explicit native contract fixture capability once".into(),
                parameters: ParameterKind::OpaqueId,
                impact: ToolImpact::ComputerControl,
                resource: resource.clone(),
                authorize: Arc::new(move |_, _, phase| {
                    seen.lock().unwrap().push(phase);
                    permission.load(Ordering::Acquire)
                        && (phase == ToolAuthorizationPhase::Continue
                            || !state.load(Ordering::Acquire))
                }),
                execute: Arc::new(move |_, live| {
                    if dispatch_used.swap(true, Ordering::AcqRel) {
                        return Err(ToolError::Stale);
                    }
                    calls.fetch_add(1, Ordering::AcqRel);
                    if revoke_during_dispatch {
                        dispatch_allowed.store(false, Ordering::Release);
                    }
                    assert_eq!(live(), !revoke_during_dispatch);
                    Ok(json!({"dispatched":true}))
                }),
            }],
            Arc::new(move || Some(epochs.clone())),
        )
        .unwrap();
        let session = RunId::new();
        broker
            .open_session(
                session,
                BTreeSet::from([resource]),
                BackendToolControl::CoreMediated,
            )
            .unwrap();
        broker
            .change_mode(session, 1, SessionMode::FullAccess, true)
            .unwrap();
        let args = json!({"id":RunId::new()});
        let call = RunId::new();
        let pending = broker
            .prepare(session, call, "consume_control", args.clone(), 1)
            .unwrap();
        let details = broker.approval_details(session, pending.ticket, 1).unwrap();
        assert_eq!(details.arguments, args);
        assert!(
            serde_json::to_value(details)
                .unwrap()
                .get("arguments")
                .is_none(),
            "native preview context is not a public serialized field"
        );
        let result = broker.execute(session, pending.ticket, 2, &|| false);
        if revoke_during_dispatch {
            assert_eq!(result.unwrap_err(), ToolError::Denied);
        } else {
            assert_eq!(result.unwrap()["dispatched"], true);
        }
        allowed.store(true, Ordering::Release);
        assert!(
            broker
                .prepare(session, call, "consume_control", args.clone(), 3)
                .is_err()
        );
        assert!(
            broker
                .prepare(session, RunId::new(), "consume_control", args.clone(), 4)
                .is_err()
        );
        assert_eq!(count.load(Ordering::Acquire), 1);
        assert!(
            phases
                .lock()
                .unwrap()
                .contains(&ToolAuthorizationPhase::Prepare)
        );
        assert!(
            phases
                .lock()
                .unwrap()
                .contains(&ToolAuthorizationPhase::Continue)
        );
    }
}
