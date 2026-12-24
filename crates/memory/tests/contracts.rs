use memoweave_domain::*;
use memoweave_memory::*;
use memoweave_policy::UseScope;
use serde_json::json;

fn at(day: u32) -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339(&format!("2026-11-{day:02}T02:00:00Z"))
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
fn body() -> ClaimBody {
    ClaimBody {
        subject: None,
        project: None,
        predicate: "deadline".into(),
        fields: std::collections::BTreeMap::from([("deadline".into(), json!("2026-11-20"))]),
        valid: BusinessValidity::Known {
            from: at(10),
            until: None,
        },
        origin: AssertionOrigin::ModelSuggestion,
        confirmed_by_user: false,
        confidence: None,
        verifications: vec![],
        evidence: vec![],
        use_scope: UseScope::LongTerm,
    }
}
#[test]
fn a_business_change_and_a_correction_have_different_valid_and_known_times() {
    let mut original = body();
    original.validate().unwrap();
    let change = ClaimRevision {
        schema_version: 1,
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 2,
        },
        body: {
            let mut b = original.clone();
            b.fields.insert("deadline".into(), json!("2026-11-23"));
            b.valid = BusinessValidity::Known {
                from: at(13),
                until: None,
            };
            b
        },
        known_from: at(14),
        known_until: None,
        change: ProposalKind::BusinessChange,
        supersedes: None,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        field_states: std::collections::BTreeMap::new(),
    };
    let correction = ClaimRevision {
        body: {
            original
                .fields
                .insert("deadline".into(), json!("2026-11-21"));
            original
        },
        change: ProposalKind::CorrectObservation,
        ..change.clone()
    };
    let change: ClaimRevision =
        serde_json::from_value(serde_json::to_value(change).unwrap()).unwrap();
    assert_eq!(change.known_from, correction.known_from);
    assert_ne!(change.body.valid, correction.body.valid);
}
#[test]
fn unknown_identity_project_time_and_narrow_verification_never_expand_implicitly() {
    let mut b = body();
    b.valid = BusinessValidity::Unknown {
        reason: "original date absent".into(),
    };
    b.validate().unwrap();
    let encoded = serde_json::to_value(&b).unwrap();
    assert!(encoded["subject"].is_null() && encoded["project"].is_null());
    assert_eq!(encoded["valid"]["kind"], "unknown");
    assert_ne!(
        VerificationScope::FileExists,
        VerificationScope::DeliveryReceipt
    );
    b.confirmed_by_user = true;
    assert!(b.validate().is_err());
    b.confirmed_by_user = false;
    b.confidence = Some(f32::NAN);
    assert!(b.validate().is_err());
    assert!(serde_json::from_value::<ProposalKind>(json!("delete")).is_err());
}
