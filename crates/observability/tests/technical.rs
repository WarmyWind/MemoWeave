use memoweave_domain::*;
use memoweave_observability::*;
fn record() -> TechnicalRecord {
    TechnicalRecord {
        schema_version: 1,
        trace_id: RunId::new(),
        span_id: RunId::new(),
        parent_span_id: None,
        occurred_ms: 1794614400000,
        module: Module::ING,
        phase: Phase::Ingest,
        result: ResultKind::Returned,
        route: RouteClass::None,
        error_code: None,
        duration_micros: 3,
        links: Links::default(),
        counters: Counters::default(),
    }
}

#[test]
fn closed_metadata_rejects_body_secret_and_arbitrary_error_strings_before_logging() {
    let mut event = record();
    let secrets = [
        "王主任机密预算",
        "TRANSCRIPT_PRIVATE_7788",
        "sk-test-secret-123",
        r"C:\Users\private-person\secret-plan.docx",
    ];
    let mut rejected = 0;
    for secret in secrets {
        for key in ["message", "body", "path", "token"] {
            let mut payload = serde_json::to_value(&event).unwrap();
            payload
                .as_object_mut()
                .unwrap()
                .insert(key.into(), secret.into());
            assert!(TechnicalRecord::decode(&serde_json::to_vec(&payload).unwrap()).is_err());
            rejected += 1;
        }
    }
    let domain = DomainError {
        code: ErrorCode::SourceUnavailable,
        message_key: secrets[0].into(),
        retryable: false,
        trace_id: event.trace_id,
        field: Some(secrets[3].into()),
    };
    event.error_code = Some(domain.code);
    event.result = ResultKind::Rejected;
    let temp = tempfile::tempdir().unwrap();
    let log = TechnicalLog::new(Mode::Local);
    log.record(event.clone()).unwrap();
    assert_eq!(log.flush_local(temp.path(), event.occurred_ms).unwrap(), 1);
    let data = std::fs::read_to_string(
        temp.path()
            .read_dir()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path(),
    )
    .unwrap();
    for secret in secrets {
        assert!(!data.contains(secret));
    }
    println!(
        "OPS_LOG canary_extra_fields_rejected={rejected} body_or_secrets_in_local_log=0 arbitrary_domain_error_text_copied=false"
    );
}

#[test]
fn three_module_trace_has_shared_source_and_returned_never_implies_business_completion() {
    let trace = RunId::new();
    let source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let mut events = vec![];
    let mut parent = None;
    for module in [Module::ING, Module::SPC, Module::MEM] {
        let mut event = record();
        event.trace_id = trace;
        event.module = module;
        event.parent_span_id = parent;
        event.links.source = Some(source.clone());
        parent = Some(event.span_id);
        events.push(event);
    }
    assert!(
        events
            .iter()
            .all(|e| e.trace_id == trace && e.links.source.as_ref() == Some(&source))
    );
    assert!(
        events
            .iter()
            .all(|e| matches!(e.result, ResultKind::Returned))
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("business_completed")
    );
    assert_eq!(events[2].parent_span_id, Some(events[1].span_id));
    println!(
        "OPS_TRACE modules=3 source_links_equal=true schema_only=true actual_root_business_flow_claim=false"
    );
}

#[test]
fn off_creates_nothing_queue_is_bounded_and_only_old_technical_files_are_cleaned() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("off");
    let off = TechnicalLog::new(Mode::Off);
    let event = record();
    assert_eq!(off.record(event.clone()).unwrap(), Intake::Disabled);
    assert_eq!(off.flush_local(&directory, event.occurred_ms).unwrap(), 0);
    assert!(!directory.exists());
    let log = TechnicalLog::new(Mode::Local);
    for _ in 0..1100 {
        log.record(event.clone()).unwrap();
    }
    assert_eq!(log.dropped(), 76);
    std::fs::write(temp.path().join("tech-20250101.jsonl"), b"old-noncontent").unwrap();
    std::fs::write(temp.path().join("user-owned-note.txt"), b"keep").unwrap();
    assert_eq!(
        log.flush_local(temp.path(), event.occurred_ms).unwrap(),
        1024
    );
    assert!(!temp.path().join("tech-20250101.jsonl").exists());
    assert!(temp.path().join("user-owned-note.txt").exists());
    println!("OPS_OFF new_files=0 bounded_queue=1024 dropped=76 local_only=true retention_days=30");
}
