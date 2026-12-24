use memoweave_domain::*;
use memoweave_reporting::*;
use memoweave_understanding::*;
use serde_json::json;
fn at(value: &str) -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339(value)
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
#[test]
fn last_month_is_half_open_and_late_october_records_stay_in_october() {
    let now = at("2026-11-13T02:00:00Z");
    let period = ReportSpec::previous_month(&now).unwrap();
    assert_eq!(period.start.utc.to_rfc3339(), "2026-09-30T16:00:00+00:00");
    assert_eq!(period.end.utc.to_rfc3339(), "2026-10-31T16:00:00+00:00");
    let spec = ReportSpec {
        schema_version: 1,
        report_id: RunId::new(),
        question_id: RunId::new(),
        project: None,
        period: period.clone(),
        timezone: "Asia/Shanghai".into(),
        business_as_of: period.end.clone(),
        knowledge_as_of: now,
        audience: None,
        instruction: "整理上月工作".into(),
    };
    assert!(spec.in_period(&at("2026-10-12T02:00:00Z")));
    assert!(!spec.in_period(&period.end));
    assert!(spec.knowledge_as_of.utc > spec.period.end.utc);
}

#[test]
fn explicit_range_uses_inclusive_dates_in_the_report_timezone() {
    let now = at("2026-11-01T01:00:00Z");
    let date = |value| chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").unwrap();
    let start = date("2026-10-30");
    let end = date("2026-11-01");
    let period = ReportSpec::for_dates(&now, start, end).unwrap();
    assert_eq!(period.start.utc, at("2026-10-29T16:00:00Z").utc);
    assert_eq!(period.end.utc, at("2026-11-01T16:00:00Z").utc);
    assert!(ReportSpec::for_dates(&now, end, start).is_err());
    assert!(ReportSpec::for_dates(&now, start, date("2026-11-02")).is_err());
    assert!(chrono::NaiveDate::parse_from_str("2026-11-31", "%Y-%m-%d").is_err());
}
#[test]
fn plans_reviewed_documents_and_team_results_are_not_personal_verified_deliveries() {
    for (stage, contribution, level) in [
        (
            WorkStage::Planned,
            Contribution::SelfAuthored,
            EvidenceLevel::Reported,
        ),
        (
            WorkStage::Viewed,
            Contribution::ReviewedOthers,
            EvidenceLevel::Observed,
        ),
        (
            WorkStage::Delivered,
            Contribution::TeamOutcome,
            EvidenceLevel::ToolVerified,
        ),
    ] {
        let fact = ReportFact {
            id: EntityId::new(),
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            description: "虚构事实".into(),
            occurred: OccurrenceTime::Known {
                at: at("2026-10-12T02:00:00Z"),
            },
            known_at: at("2026-11-13T02:00:00Z"),
            stage,
            level,
            contribution,
            evidence: vec![],
            canonical_group: "g1".into(),
            after_period_progress: false,
            late_recorded: true,
            uncertain: vec![],
        };
        assert!(!fact.verified_personal_delivery());
    }
}
#[test]
fn ast_rejects_active_structures_but_preserves_their_spelling_as_plain_text() {
    for block in [
        json!({"kind":"ooxml","xml":"<w:p/>"}),
        json!({"kind":"macro","name":"AutoOpen"}),
        json!({"kind":"paragraph","text":"hello","sources":[],"external_relationship":"https://example.invalid"}),
    ] {
        assert!(serde_json::from_value::<ReportBlock>(block).is_err());
    }
    let ast = ReportAst {
        schema_version: 1,
        title: "汇报草稿".into(),
        blocks: vec![ReportBlock::Paragraph {
            text: "<script>literal</script> ../普通文本".into(),
            sources: vec![],
        }],
        source_index: vec![],
    };
    ast.validate().unwrap();
    let output: ReportAst = serde_json::from_value(serde_json::to_value(&ast).unwrap()).unwrap();
    assert_eq!(output.title, ast.title);
}
