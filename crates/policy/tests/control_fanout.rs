use memoweave_policy::{ObservedState, control_fanout::*};

#[test]
fn dispatch_never_confirms_offline_phone_and_late_owner_receipts_are_fenced() {
    let mut f = ControlFanout::new(0).unwrap();
    let tickets = f.stop(10).unwrap();
    assert!(f.snapshot().blocked);
    assert!(
        f.snapshot()
            .endpoints
            .iter()
            .all(|e| !e.confirmed && e.observed == ObservedState::Unknown)
    );
    assert!(!f.resume(1).unwrap());
    for ticket in tickets.iter().filter(|t| t.endpoint.local()) {
        assert!(
            f.observe(ticket, ObservedState::Stopped, Some(77), 20)
                .unwrap()
        );
    }
    assert!(f.snapshot().local_confirmed);
    assert!(
        !f.snapshot()
            .endpoints
            .iter()
            .find(|e| e.endpoint == StopEndpoint::Phone)
            .unwrap()
            .confirmed
    );
    assert!(f.resume(1).unwrap());
    let newest = f.stop(30).unwrap();
    for old in &tickets {
        assert!(!f.observe(old, ObservedState::Stopped, None, 40).unwrap());
    }
    assert!(f.snapshot().endpoints.iter().all(|e| !e.confirmed));
    assert!(
        f.observe(&newest[0], ObservedState::Stopped, Some(80), 41)
            .unwrap()
    );
}

#[test]
fn duplicate_stop_is_idempotent_and_forged_or_active_receipts_do_not_confirm() {
    let mut f = ControlFanout::new(7).unwrap();
    let first = f.stop(1).unwrap();
    let second = f.stop(2).unwrap();
    assert_eq!(first[0].operation, second[0].operation);
    assert_eq!(f.snapshot().version, 8);
    assert!(
        !f.observe(&first[0], ObservedState::Active, None, 3)
            .unwrap()
    );
    let mut forged = first[0].clone();
    forged.intent.operation_id = memoweave_domain::RunId::new();
    assert!(!f.observe(&forged, ObservedState::Stopped, None, 3).unwrap());
    assert!(
        f.observe(&first[0], ObservedState::Unavailable, None, 3)
            .unwrap()
    );
    assert!(
        !f.snapshot()
            .endpoints
            .iter()
            .find(|e| e.endpoint == first[0].endpoint)
            .unwrap()
            .confirmed
    );
    assert!(!f.resume(8).unwrap());
}

#[test]
fn reopening_a_controller_has_no_old_boot_receipts() {
    let mut old = ControlFanout::new(0).unwrap();
    let prior = old.stop(0).unwrap();
    let mut current = ControlFanout::new(old.snapshot().version).unwrap();
    current.stop(1).unwrap();
    assert!(
        !current
            .observe(&prior[0], ObservedState::Stopped, None, 2)
            .unwrap()
    );
}
