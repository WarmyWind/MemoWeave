use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::VerificationScope;
use memoweave_policy::UseScope;
use memoweave_understanding::*;
struct Resolver {
    reference: EvidenceRef,
}
fn at() -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339("2026-11-13T02:00:00Z")
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
impl EvidenceResolver for Resolver {
    fn resolve(
        &self,
        reference: &EvidenceRef,
        scope: &UseScope,
    ) -> Result<ResolvedEvidence, IngestionError> {
        if *reference != self.reference {
            return Err(IngestionError::Invalid);
        }
        let unavailable = Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        };
        Ok(ResolvedEvidence {
            reference: reference.clone(),
            current_revision: reference.source_revision.clone(),
            availability: SourceAvailability {
                raw: Availability::Available,
                transcript: Availability::Available,
                excerpt: Availability::Available,
                image: unavailable,
            },
            exact_text: Some("原话称已经上线，屏幕有提交按钮。".into()),
            use_scope: scope.clone(),
            canonical_group: "one-observation".into(),
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: at() },
                captured_at: at(),
                received_at: at(),
                recorded_at: at(),
                valid: None,
                monotonic: None,
            },
            source_kind: SourceKind::Microphone,
        })
    }
}
fn fixture() -> (Resolver, WorkEventProposal) {
    let reference = EvidenceRef {
        source: SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        },
        source_revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            start_char: 0,
            end_char: "原话称已经上线，屏幕有提交按钮。".chars().count() as u32,
        },
    };
    let event = WorkEventProposal {
        schema_version: 1,
        proposal_id: RunId::new(),
        episode_id: EntityId::new(),
        thread_id: None,
        project: None,
        actor: None,
        stage: WorkStage::Delivered,
        level: EvidenceLevel::Reported,
        origin: ObservationOrigin::Utterance,
        model_generated: true,
        contribution: Contribution::Unknown,
        evidence: vec![FieldEvidence {
            field: "stage".into(),
            reference: reference.clone(),
            exact_quote: Some("原话称已经上线，屏幕有提交按钮。".into()),
        }],
        claimed_receipt: None,
        use_scope: UseScope::LongTerm,
    };
    (Resolver { reference }, event)
}
#[test]
fn reported_visible_and_tool_verified_results_keep_distinct_scopes() {
    let (resolver, reported) = fixture();
    reported.validate(&resolver, &[]).unwrap();
    let mut visible = reported.clone();
    visible.origin = ObservationOrigin::VisibleState;
    visible.level = EvidenceLevel::Observed;
    assert!(visible.validate(&resolver, &[]).is_err());
    visible.stage = WorkStage::SubmissionAttempted;
    visible.validate(&resolver, &[]).unwrap();
    let mut tool = reported;
    tool.model_generated = false;
    tool.origin = ObservationOrigin::ToolReceipt;
    tool.level = EvidenceLevel::ToolVerified;
    let receipt = RegisteredReceipt {
        id: RunId::new(),
        scope: VerificationScope::FileExists,
        evidence: resolver.reference.clone(),
    };
    tool.claimed_receipt = Some(receipt.id);
    assert!(
        tool.validate(&resolver, std::slice::from_ref(&receipt))
            .is_err()
    );
    tool.stage = WorkStage::SavedCopy;
    assert!(
        tool.validate(&resolver, std::slice::from_ref(&receipt))
            .is_err()
    );
    tool.stage = WorkStage::ArtifactAvailable;
    tool.validate(&resolver, &[receipt]).unwrap();
}
#[test]
fn one_episode_can_contain_two_assignments_and_one_thread_can_cross_days() {
    let (_, mut one) = fixture();
    one.stage = WorkStage::Assigned;
    let mut two = one.clone();
    two.proposal_id = RunId::new();
    assert_eq!(one.episode_id, two.episode_id);
    let first = Episode {
        id: one.episode_id,
        observations: vec![one.evidence[0].reference.clone()],
        occurred: OccurrenceTime::Known { at: at() },
        thread_ids: vec![],
        summary_dependency: None,
    };
    let mut second = first.clone();
    second.id = EntityId::new();
    if let OccurrenceTime::Known { at } = &mut second.occurred {
        at.utc += chrono::Duration::days(1);
    }
    let thread = WorkThread {
        id: EntityId::new(),
        project: None,
        objective: "核对预算".into(),
        episodes: vec![first.id, second.id],
        object_ids: vec![],
        possible_links: vec![],
    };
    let round: WorkThread = serde_json::from_value(serde_json::to_value(&thread).unwrap()).unwrap();
    assert_eq!(round.episodes.len(), 2);
    assert_ne!(first.occurred, second.occurred);
}
#[test]
fn invented_spans_and_model_receipt_claims_are_rejected() {
    let (resolver, mut event) = fixture();
    event.evidence[0].reference.source_revision.number = 2;
    assert!(event.validate_from_model(&resolver).is_err());
    event.evidence[0].reference = resolver.reference.clone();
    event.claimed_receipt = Some(RunId::new());
    event.level = EvidenceLevel::ToolVerified;
    assert!(event.validate_from_model(&resolver).is_err());
    event.model_generated = false;
    assert!(event.validate_from_model(&resolver).is_err());
}
