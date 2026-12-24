//! Real SQLCipher/ING/UND; authored clock, grants and outcome authority.
use super::*;
use memoweave_domain::ports::*;
use memoweave_understanding::{context::*, lifecycle::*};
use std::time::Instant;
#[test]
#[ignore = "isolated actual SQLCipher metadata measurement; explicit invocation"]
fn actual_understanding_lifecycle_metadata_performance() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let at = Instant::now();
    let mut targets = Vec::new();
    for n in 0..100 {
        let (cmd, _) = event(
            &s,
            &format!("authored lifecycle metadata record {n}: planned, not delivered"),
            UseScope::LongTerm,
        );
        targets.push(cmd.proposal.evidence[0].reference.source.clone());
    }
    let seed_ms = at.elapsed().as_secs_f64() * 1000.0;
    let p = port(&s, Arc::new(|_| true));
    let c = command(targets, LifecycleAction::Export);
    let at = Instant::now();
    assert_eq!(p.prepare_export(&c).unwrap(), 200);
    let prepare_ms = at.elapsed().as_secs_f64() * 1000.0;
    let seq = s.db.memory_seq().unwrap();
    let mut inspect = Vec::new();
    for _ in 0..30 {
        let at = Instant::now();
        assert_eq!(p.inspect(&c).unwrap().len(), 200);
        inspect.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    let mut export = Vec::new();
    for _ in 0..10 {
        let at = Instant::now();
        let mut cursor = None;
        let mut total = 0;
        loop {
            let page = p.export(&c, cursor.as_deref(), 128).unwrap();
            total += page.objects.len();
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(total, 200);
        export.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    inspect.sort_by(f64::total_cmp);
    export.sort_by(f64::total_cmp);
    let mut delete = c;
    delete.action = LifecycleAction::Delete;
    let at = Instant::now();
    assert!(p.apply(&delete).unwrap().complete);
    let cleanup_ms = at.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(s.rows(), 0);
    assert_eq!(count(&s, "und_observations"), 0);
    println!(
        "UND_LIFECYCLE_PERF {}",
        serde_json::json!({"actual_sqlcipher":true,"actual_ing":true,"model_called":false,"build":"debug","seed_sources":100,"seed_events":100,"portable_objects":200,"seed_ms":seed_ms,"prepare_projection_ms":prepare_ms,"inspect_samples":30,"inspect_p50_ms":inspect[14],"inspect_p95_ms":inspect[28],"export_full_scan_samples":10,"export_full_scan_p50_ms":export[4],"export_full_scan_p95_ms":export[9],"export_writes":false,"cleanup_single_ms":cleanup_ms})
    );
}
fn port(s: &Setup, gate: UnderstandingLifecycleGate) -> UnderstandingLifecycle {
    let boot = BootId::new();
    let context = Arc::new(ContextTracker::new(
        s.sources.clone(),
        s.memory.clone(),
        Arc::new(move || ContextInstant {
            boot,
            monotonic_ms: 1,
            wall: at(13),
        }),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    UnderstandingLifecycle::new(s.episodes.clone(), s.outcomes.clone(), context)
        .with_authority(gate)
}
fn command(targets: Vec<SourceRef>, action: LifecycleAction) -> LifecycleCommand {
    LifecycleCommand {
        operation_id: RunId::new(),
        action,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(),
            allowed_sources: targets.clone(),
            purpose: "authored-und-lifecycle-contract".into(),
        },
        targets,
        artifacts: LifecycleArtifacts::AllArtifacts,
    }
}
fn event(s: &Setup, text: &str, scope: UseScope) -> (OutcomeCommand, WorkEventRecord) {
    let mut cmd = s.command(
        ObservationOrigin::ImportedMaterial,
        SourceKind::ImportedDocument,
        scope,
        text,
    );
    cmd.proposal.stage = WorkStage::Planned;
    s.register(
        &cmd,
        OutcomeActivity::Reported,
        None,
        Participation::Unknown,
        CreationOrigin::Unknown,
    );
    let event = s.outcomes.adopt(cmd.clone()).unwrap();
    (cmd, event)
}
fn count(s: &Setup, table: &str) -> i64 {
    s.db.read_view()
        .query(|db| db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)))
        .unwrap()
}

#[test]
fn text_expiry_cleans_work_history_and_retains_independent_topics_and_reviews() {
    use memoweave_understanding::{
        episodes::{LinkStrength, TopicBinding, binding_confirmation},
        project_reviews::*,
    };
    use std::collections::HashSet;
    let directory = tempfile::tempdir().unwrap();
    let due_sources = Arc::new(Mutex::new(HashSet::new()));
    let gate = due_sources.clone();
    let s = Setup::with_text_gate(
        directory.path(),
        Arc::new(move |r| !gate.lock().unwrap().contains(&r.source)),
        true,
    );
    let scope = UseScope::LongTerm;
    let (expired, expired_event) = event(&s, "EXPIRED_WORK_QUOTE_6914", scope.clone());
    let (_, stable_event) = event(&s, "independent authored observation", scope.clone());
    let local_scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let (_, local_event) = event(&s, "independent active temporary run", local_scope.clone());
    let (graph_events, partial) = s.outcomes.long_term_events_for_episodes(
        &[stable_event.event.episode_id, local_event.event.episode_id],
        &epochs(),
    ).unwrap();
    assert!(!partial);
    assert_eq!(graph_events.iter().map(|row| row.id).collect::<Vec<_>>(), vec![stable_event.id]);
    let stable = s.source(
        "independent working material",
        SourceKind::ImportedDocument,
        scope.clone(),
        14,
    );
    let mut topic = TopicBinding {
        goal_id: EntityId::new(),
        project: None,
        objective: "Independently witnessed objective".into(),
        object_ids: vec![],
        strength: LinkStrength::Explicit,
        evidence: vec![],
    };
    let text = binding_confirmation(&topic);
    let old_topic = s.source(&text, SourceKind::UserCorrection, scope.clone(), 13);
    let kept_topic = s.source(&text, SourceKind::UserCorrection, scope.clone(), 14);
    topic.evidence = vec![old_topic.clone(), kept_topic.clone()];
    let group = s
        .episodes
        .ingest(ObservationInput {
            operation_id: JobId::new(),
            producer_item: "record-with-two-topic-witnesses".into(),
            evidence: stable.clone(),
            origin: ObservationOrigin::ImportedMaterial,
            lane: "independent".into(),
            topic: Some(topic),
            possible_thread_ids: vec![],
            use_scope: scope.clone(),
            processing_epochs: epochs(),
        })
        .unwrap();
    s.episodes
        .summarize(
            JobId::new(),
            group.episode_id,
            &scope,
            "SUMMARY_WITH_DUE_TOPIC_6711".into(),
            "authored-summary".into(),
            epochs(),
        )
        .unwrap();
    let make_review = |day, expected_review| {
        let intent = ProjectReviewIntent {
            operation: RunId::new(),
            event: stable_event.id,
            expected_fingerprint: stable_event.fingerprint.clone(),
            expected_review,
            project: None,
            use_scope: scope.clone(),
            epochs: epochs(),
            known_at: at(day),
        };
        let confirmation = s.source(
            &project_review_confirmation(&intent),
            SourceKind::UserCorrection,
            scope.clone(),
            day,
        );
        let review = s
            .outcomes
            .correct_project(
                ProjectReviewCommand {
                    intent,
                    confirmation: confirmation.clone(),
                },
                &|| true,
            )
            .unwrap();
        (review.revision, confirmation)
    };
    let (prior_review, old_review_proof) = make_review(14, None);
    let (new_review, kept_review_proof) = make_review(15, Some(prior_review));

    let source = expired.proposal.evidence[0].reference.source.clone();
    let targets = [
        source.clone(),
        old_topic.source.clone(),
        old_review_proof.source.clone(),
    ];
    let deadline = at(16).utc.timestamp_millis();
    let entries = targets
        .iter()
        .cloned()
        .map(|r| (r, deadline))
        .collect::<Vec<_>>();
    let provider = port(&s, Arc::new(|_| true));
    let export_scope = command(
        vec![
            stable.source.clone(),
            old_topic.source.clone(),
            kept_topic.source.clone(),
        ],
        LifecycleAction::Export,
    );
    assert!(provider.prepare_export(&export_scope).unwrap() > 0);
    assert!(
        s.episodes
            .episode(group.episode_id, &scope)
            .unwrap()
            .summary
            .is_some()
    );
    assert!(
        provider
            .expire_text_if_due(&entries, epochs(), || false)
            .is_err()
    );
    assert_eq!(s.rows(), 2);

    due_sources.lock().unwrap().extend(targets.iter().cloned());
    let before_sweep = s.episodes.episode(group.episode_id, &scope).unwrap();
    assert_eq!(
        before_sweep.record.episode.observations,
        vec![stable.clone()]
    );
    assert!(before_sweep.summary.is_none() && before_sweep.record.episode.thread_ids.is_empty());
    for source in &targets {
        s.sources
            .expire_text_if_due(source, deadline, epochs(), |s, at| {
                at == deadline && due_sources.lock().unwrap().contains(s)
            })
            .unwrap();
        assert!(
            !s.sources
                .display_raw_bytes(source, &scope)
                .unwrap()
                .is_empty()
        );
    }

    let interrupted = std::cell::Cell::new(0);
    assert!(
        provider
            .expire_text_if_due(&entries, epochs(), || {
                interrupted.set(interrupted.get() + 1);
                interrupted.get() < 5
            })
            .is_err()
    );
    assert_eq!(interrupted.get(), 5);
    assert_eq!(count(&s, "und_summary_history"), 0);
    assert_eq!(s.rows(), 2);

    let begin = Instant::now();
    provider
        .expire_text_if_due(&entries, epochs(), || true)
        .unwrap();
    let cleanup_ms = begin.elapsed().as_secs_f64() * 1000.0;
    let after = s.episodes.episode(group.episode_id, &scope).unwrap();
    assert_eq!(after.record.episode.observations, vec![stable]);
    assert!(after.summary.is_none());
    assert_eq!(after.record.episode.thread_ids, group.thread_ids);
    assert_eq!(
        s.episodes
            .thread(group.thread_ids[0], &scope)
            .unwrap()
            .binding
            .unwrap()
            .evidence,
        vec![kept_topic]
    );
    assert!(
        s.outcomes
            .event(expired_event.id, &scope, &epochs())
            .is_err()
    );
    assert_eq!(s.rows(), 1);
    assert!(
        s.outcomes
            .event(local_event.id, &local_scope, &epochs())
            .is_ok()
    );
    assert_eq!(count(&s, "und_summary_history"), 0);
    assert_eq!(count(&s, "und_portable_revisions"), 0);
    assert_eq!(count(&s, "und_project_review_operations"), 1);
    let current = s
        .outcomes
        .event(stable_event.id, &scope, &epochs())
        .unwrap();
    assert_eq!(current.project_review, Some(new_review));
    assert_eq!(current.project_review_confirmation, Some(kept_review_proof));
    assert!(
        s.outcomes
            .event_as_known(stable_event.id, &scope, &epochs(), &at(14))
            .is_err()
    );
    assert_eq!(count(&s, "und_source_denials"), 0);
    let seq = s.db.memory_seq().unwrap();
    provider
        .expire_text_if_due(&entries, epochs(), || true)
        .unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    println!(
        "UND_TEXT_CLEANUP sources=3 removed_events=1 retained_topic_proofs=1 retained_review_revisions=1 unrelated_temporary_retained=true raw_preserved=true interrupted_phase_resumed=true replay_writes=0 resumed_cleanup_ms={cleanup_ms:.3}"
    );
}

#[test]
fn parsed_excerpt_expiry_removes_derived_work_while_same_revision_transcript_survives() {
    let directory = tempfile::tempdir().unwrap();
    let expired_parents = Arc::new(Mutex::new(std::collections::HashSet::new()));
    let gate = expired_parents.clone();
    let s = Setup::with_text_gate(
        directory.path(),
        Arc::new(move |r| !gate.lock().unwrap().contains(&r.source)),
        true,
    );
    let scope = UseScope::LongTerm;
    let original = s.source(
        "独立保存原件",
        SourceKind::ImportedDocument,
        scope.clone(),
        14,
    );
    let parent = s.source(
        "最初会议记录",
        SourceKind::ImportedDocument,
        scope.clone(),
        12,
    );
    let excerpt = "Derived work record TW_276401";
    let retained = "Independent transcript witness TW_901316";
    let transcript = DocumentUnit::TranscriptSegment {
        segment_zero_based: 0,
    };
    let mixed = s
        .sources
        .publish_representation(
            &original.source,
            &original.source_revision,
            RepresentationView {
                source: original.source.clone(),
                revision: original.source_revision.clone(),
                units: vec![
                    ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: excerpt.into(),
                        audio_range: None,
                    },
                    ParsedUnit {
                        unit: transcript.clone(),
                        text: retained.into(),
                        audio_range: None,
                    },
                ],
                gaps: vec![],
                image_layout: None,
                audio_layout: Some(AudioLayout {
                    samples_per_channel: 16_000,
                    sample_rate: 16_000,
                    channels: 1,
                }),
                extensions: vec![RepresentationExtension {
                    artifact: TextArtifact::Excerpt,
                    schema_version: 1,
                    namespace: "und_lifecycle_test".into(),
                    payload: serde_json::json!({"text":excerpt}),
                    dependencies: vec![parent.clone()],
                }],
            },
            false,
        )
        .unwrap();
    let capture = |unit, text: &str, lane: &str, summary: &str| {
        let reference = EvidenceRef {
            source: mixed.source.clone(),
            source_revision: mixed.revision.clone(),
            locator: EvidenceLocator::Text {
                unit,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        };
        let observation = s
            .episodes
            .ingest(ObservationInput {
                operation_id: JobId::new(),
                producer_item: lane.into(),
                evidence: reference.clone(),
                origin: ObservationOrigin::ImportedMaterial,
                lane: lane.into(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: scope.clone(),
                processing_epochs: epochs(),
            })
            .unwrap();
        s.episodes
            .summarize(
                JobId::new(),
                observation.episode_id,
                &scope,
                summary.into(),
                "authored-summary".into(),
                epochs(),
            )
            .unwrap();
        let cmd = OutcomeCommand {
            operation: JobId::new(),
            logical_action: RunId::new(),
            proposal: WorkEventProposal {
                schema_version: 1,
                proposal_id: RunId::new(),
                episode_id: observation.episode_id,
                thread_id: None,
                project: None,
                actor: None,
                stage: WorkStage::Planned,
                level: EvidenceLevel::Reported,
                origin: ObservationOrigin::ImportedMaterial,
                model_generated: true,
                contribution: Contribution::SelfAuthored,
                evidence: vec![FieldEvidence {
                    field: "action".into(),
                    reference,
                    exact_quote: Some(text.into()),
                }],
                claimed_receipt: None,
                use_scope: scope.clone(),
            },
            object: None,
            links: vec![],
            epochs: epochs(),
        };
        s.register(
            &cmd,
            OutcomeActivity::Reported,
            None,
            Participation::Unknown,
            CreationOrigin::Unknown,
        );
        (observation, s.outcomes.adopt(cmd).unwrap())
    };
    let (removed_obs, removed_event) = capture(
        DocumentUnit::Text,
        excerpt,
        "expired-excerpt",
        "Expired derived work summary",
    );
    let (kept_obs, kept_event) = capture(
        transcript,
        retained,
        "independent-transcript",
        "Independent retained work summary",
    );
    assert_ne!(removed_obs.episode_id, kept_obs.episode_id);
    assert_eq!(count(&s, "und_summary_history"), 2);
    assert_eq!(s.rows(), 2);
    expired_parents
        .lock()
        .unwrap()
        .insert(parent.source.clone());
    assert!(
        s.outcomes
            .event(removed_event.id, &scope, &epochs())
            .is_err()
    );
    assert!(s.outcomes.event(kept_event.id, &scope, &epochs()).is_ok());
    let deadline = at(16).utc.timestamp_millis();
    let due = |source: &SourceRef, at| *source == parent.source && at == deadline;
    s.sources
        .expire_text_if_due(&parent.source, deadline, epochs(), due)
        .unwrap();
    let receipt = s
        .sources
        .expire_dependent_text_if_due(&parent.source, deadline, epochs(), due)
        .unwrap();
    assert_eq!(receipt.affected.len(), 1);
    let entries = [(parent.source, deadline, receipt.affected.as_slice())];
    let provider = port(&s, Arc::new(|_| true));
    let calls = std::cell::Cell::new(0);
    assert!(
        provider
            .expire_dependent_text_if_due(&entries, epochs(), || {
                calls.set(calls.get() + 1);
                calls.get() < 5
            })
            .is_err()
    );
    assert_eq!(calls.get(), 5);
    assert_eq!(count(&s, "und_summary_history"), 1);
    assert_eq!(s.rows(), 2);
    let started = Instant::now();
    provider
        .expire_dependent_text_if_due(&entries, epochs(), || true)
        .unwrap();
    let cleanup_ms = started.elapsed().as_secs_f64() * 1_000.;
    assert_eq!(count(&s, "und_summary_history"), 1);
    assert_eq!(count(&s, "und_observations"), 1);
    assert_eq!(s.rows(), 1);
    assert!(s.episodes.episode(removed_obs.episode_id, &scope).is_err());
    assert!(
        s.episodes
            .episode(kept_obs.episode_id, &scope)
            .unwrap()
            .summary
            .is_some()
    );
    assert_eq!(
        s.sources.display_raw_bytes(&mixed.source, &scope).unwrap(),
        "独立保存原件".as_bytes()
    );
    let seq = s.db.memory_seq().unwrap();
    provider
        .expire_dependent_text_if_due(&entries, epochs(), || true)
        .unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    let fixture_authority = s.facts.lock().unwrap().clone();
    drop(provider);
    drop(s);
    let cold = Setup::new(directory.path());
    *cold.facts.lock().unwrap() = fixture_authority;
    assert_eq!(cold.rows(), 1);
    assert!(
        cold.outcomes
            .event(removed_event.id, &scope, &epochs())
            .is_err()
    );
    assert!(
        cold.outcomes
            .event(kept_event.id, &scope, &epochs())
            .is_ok()
    );
    assert!(
        cold.episodes
            .episode(kept_obs.episode_id, &scope)
            .unwrap()
            .summary
            .is_some()
    );
    println!(
        "UND_DEPENDENT_TEXT_EXPIRY removed_events=1 removed_observations=1 removed_historical_summaries=1 independent_event_retained=true independent_summary_retained=true raw_kept=true interrupted_phase_resumed=true cold_verified=true replay_writes=0 resumed_cleanup_ms={cleanup_ms:.3}"
    );
}

#[test]
fn actual_portable_projection_revisions_are_persistent_stable_paged_and_never_grant_execution() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let (a, ea) = event(
        &s,
        "authored original A: planned, not delivered",
        UseScope::LongTerm,
    );
    let (b, eb) = event(
        &s,
        "authored original B: unknown result",
        UseScope::LongTerm,
    );
    let p = port(&s, Arc::new(|_| true));
    assert!(p.capabilities().export);
    let c = command(
        vec![
            a.proposal.evidence[0].reference.source.clone(),
            b.proposal.evidence[0].reference.source.clone(),
        ],
        LifecycleAction::Export,
    );
    assert!(p.export(&c, None, 128).is_err());
    assert_eq!(p.prepare_export(&c).unwrap(), 4);
    let seq = s.db.memory_seq().unwrap();
    let all = p.export(&c, None, 128).unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    assert_eq!(all.objects.len(), 4);
    assert!(all.next.is_none());
    assert_eq!(
        all.objects
            .iter()
            .filter(|o| o.kind == PortableKind::Episode)
            .count(),
        2
    );
    assert_eq!(
        all.objects
            .iter()
            .filter(|o| o.kind == PortableKind::Outcome)
            .count(),
        2
    );
    for o in &all.objects {
        assert_eq!(o.body["restored_execution_authority"], false);
        assert_eq!(o.revision.number, 1);
        if o.kind == PortableKind::Outcome {
            assert!(o.body.get("command").is_none());
            assert_eq!(o.body["event"]["stage"], "planned");
            assert!(o.revision.entity_id == ea.id || o.revision.entity_id == eb.id);
        }
    }
    let mut cursor = None;
    let mut ids = Vec::new();
    loop {
        let page = p.export(&c, cursor.as_deref(), 1).unwrap();
        ids.extend(page.objects.iter().map(|o| o.revision.revision_id));
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        ids,
        all.objects
            .iter()
            .map(|o| o.revision.revision_id)
            .collect::<Vec<_>>()
    );
    assert_eq!(count(&s, "und_portable_revisions"), 4);
    drop(p);
    drop(s);
    let s = Setup::new(temp.path());
    for cmd in [&a, &b] {
        s.register(
            cmd,
            OutcomeActivity::Reported,
            None,
            Participation::Unknown,
            CreationOrigin::Unknown,
        );
    }
    let p = port(&s, Arc::new(|_| true));
    let cold = p
        .export(
            &command(c.targets.clone(), LifecycleAction::Export),
            None,
            128,
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(&cold.objects).unwrap(),
        serde_json::to_value(&all.objects).unwrap()
    );
    assert_eq!(count(&s, "und_portable_revisions"), 4);
}
#[test]
fn delete_and_exclude_remove_only_affected_business_rows_and_old_inputs_cannot_be_reingested() {
    for action in [LifecycleAction::Delete, LifecycleAction::Exclude] {
        let temp = tempfile::tempdir().unwrap();
        let s = Setup::new(temp.path());
        let (a, ea) = event(&s, "authored removable source A", UseScope::LongTerm);
        let (b, eb) = event(&s, "authored independent source B", UseScope::LongTerm);
        let p = port(&s, Arc::new(|_| true));
        let source = a.proposal.evidence[0].reference.source.clone();
        let c = command(vec![source.clone()], action);
        assert_eq!(p.inspect(&c).unwrap().len(), 2);
        let export = command(
            vec![
                source.clone(),
                b.proposal.evidence[0].reference.source.clone(),
            ],
            LifecycleAction::Export,
        );
        p.prepare_export(&export).unwrap();
        assert_eq!(p.export(&export, None, 128).unwrap().objects.len(), 4);
        assert!(p.apply(&c).unwrap().complete);
        assert!(p.apply(&c).unwrap().complete);
        assert_eq!(s.rows(), 1);
        assert_eq!(count(&s, "und_observations"), 1);
        assert_eq!(count(&s, "und_portable_revisions"), 2);
        assert!(
            s.outcomes
                .event(ea.id, &UseScope::LongTerm, &epochs())
                .is_err()
        );
        assert!(
            s.outcomes
                .event(eb.id, &UseScope::LongTerm, &epochs())
                .is_ok()
        );
        assert!(s.sources.current(&source, &UseScope::LongTerm).is_ok());
        let mut fresh = a.clone();
        fresh.operation = JobId::new();
        fresh.logical_action = RunId::new();
        assert!(s.outcomes.adopt(fresh).is_err());
        let old = a.proposal.evidence[0].reference.clone();
        assert!(
            s.episodes
                .ingest(ObservationInput {
                    operation_id: JobId::new(),
                    producer_item: "fresh-after-denial".into(),
                    evidence: old,
                    origin: ObservationOrigin::ImportedMaterial,
                    lane: "authored-und-lifecycle".into(),
                    topic: None,
                    possible_thread_ids: vec![],
                    use_scope: UseScope::LongTerm,
                    processing_epochs: epochs()
                })
                .is_err()
        );
        let mut conflicting = c.clone();
        conflicting.targets = vec![b.proposal.evidence[0].reference.source.clone()];
        conflicting.scope.allowed_sources = conflicting.targets.clone();
        assert!(p.apply(&conflicting).is_err());
        assert!(
            s.outcomes
                .event(eb.id, &UseScope::LongTerm, &epochs())
                .is_ok()
        );
        drop(p);
        drop(s);
        let s = Setup::new(temp.path());
        assert!(
            s.episodes
                .ingest(ObservationInput {
                    operation_id: JobId::new(),
                    producer_item: "cold-after-denial".into(),
                    evidence: a.proposal.evidence[0].reference.clone(),
                    origin: ObservationOrigin::ImportedMaterial,
                    lane: "authored-und-lifecycle".into(),
                    topic: None,
                    possible_thread_ids: vec![],
                    use_scope: UseScope::LongTerm,
                    processing_epochs: epochs()
                })
                .is_err()
        );
    }
}
#[test]
fn scope_limits_mutation_cursors_and_final_authority_are_checked() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let (a, _) = event(&s, "authored limited export A", UseScope::LongTerm);
    let p = port(&s, Arc::new(|_| true));
    let c = command(
        vec![a.proposal.evidence[0].reference.source.clone()],
        LifecycleAction::Export,
    );
    assert!(p.export(&c, None, 0).is_err());
    assert!(p.export(&c, None, 129).is_err());
    assert!(p.export(&c, Some("invalid-cursor"), 1).is_err());
    p.prepare_export(&c).unwrap();
    let first = p.export(&c, None, 1).unwrap();
    let mut wrong = c.clone();
    wrong.scope.allowed_sources.clear();
    assert!(p.export(&wrong, None, 128).is_err());
    wrong = c.clone();
    wrong.artifacts = LifecycleArtifacts::BinaryOnly;
    assert!(p.inspect(&wrong).is_err());
    let id = a.proposal.episode_id;
    s.episodes
        .summarize(
            JobId::new(),
            id,
            &UseScope::LongTerm,
            "authored changed summary".into(),
            "authored-control-no-model".into(),
            epochs(),
        )
        .unwrap();
    assert!(p.export(&c, first.next.as_deref(), 1).is_err());
    p.prepare_export(&c).unwrap();
    let updated = p.export(&c, None, 128).unwrap();
    let episode = updated
        .objects
        .iter()
        .find(|o| o.kind == PortableKind::Episode)
        .unwrap();
    assert_eq!(episode.revision.number, 2);
    let checks = Arc::new(AtomicUsize::new(0));
    let checked = checks.clone();
    let p = port(
        &s,
        Arc::new(move |_| checked.fetch_add(1, Ordering::SeqCst) == 0),
    );
    let mut delete = c;
    delete.action = LifecycleAction::Delete;
    assert!(p.apply(&delete).is_err());
    assert_eq!(count(&s, "und_lifecycle_operations"), 0);
    assert_eq!(count(&s, "und_source_denials"), 0);
    assert_eq!(s.rows(), 1);
}
#[test]
fn reindex_withdraws_old_derivatives_without_permanent_source_denial_and_r1_never_exports() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let (a, _) = event(&s, "authored source ready for reparse", UseScope::LongTerm);
    let scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let (r1, _) = event(&s, "authored temporary material must not migrate", scope);
    let p = port(&s, Arc::new(|_| true));
    let export = command(
        vec![r1.proposal.evidence[0].reference.source.clone()],
        LifecycleAction::Export,
    );
    assert!(p.export(&export, None, 128).unwrap().objects.is_empty());
    assert_eq!(count(&s, "und_portable_revisions"), 0);
    let c = command(
        vec![a.proposal.evidence[0].reference.source.clone()],
        LifecycleAction::Reindex,
    );
    assert!(p.apply(&c).unwrap().complete);
    assert_eq!(s.rows(), 0);
    assert_eq!(count(&s, "und_source_denials"), 0);
    let result = s.episodes.ingest(ObservationInput {
        operation_id: JobId::new(),
        producer_item: "fresh-after-reindex".into(),
        evidence: a.proposal.evidence[0].reference.clone(),
        origin: ObservationOrigin::ImportedMaterial,
        lane: "authored-und-reindex".into(),
        topic: None,
        possible_thread_ids: vec![],
        use_scope: UseScope::LongTerm,
        processing_epochs: epochs(),
    });
    assert!(result.is_ok());
}
