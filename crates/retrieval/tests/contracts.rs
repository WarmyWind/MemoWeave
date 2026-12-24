use memoweave_domain::*;
use memoweave_policy::UseScope;
use memoweave_retrieval::*;
fn query(text: &str) -> QuerySpec {
    QuerySpec {
        schema_version: 1,
        query_id: RunId::new(),
        revision: 1,
        text: text.into(),
        event_refs: vec![],
        project_hint: None,
        period: None,
        known_at: None,
        use_scope: UseScope::LongTerm,
    }
}
#[test]
fn free_text_requires_neither_event_selection_nor_execution_authority() {
    let q = query("帮我处理刚才的活");
    q.validate().unwrap();
    assert!(q.event_refs.is_empty());
    let mut value = serde_json::to_value(&q).unwrap();
    value["execution_grant"] = serde_json::json!("forged");
    assert!(serde_json::from_value::<QuerySpec>(value).is_err());
}
#[test]
fn current_history_and_report_use_different_retrieval_modes() {
    assert_eq!(query("现在的期限是哪天").mode(), QueryMode::Current);
    assert_eq!(
        query("当时为什么改期").mode(),
        QueryMode::HistoryExplanation
    );
    assert_eq!(
        query("整理上个月的工作汇报").mode(),
        QueryMode::PeriodEnumeration
    );
}
#[test]
fn missing_evidence_and_competing_projects_remain_specific_gaps() {
    let gap = ContextGap {
        code: "ambiguous_project".into(),
        description: "两个灯塔项目分别属于甲组和乙组，需要确定本次范围".into(),
        relevant_sources: vec![],
        competing_objects: vec![EntityId::new(), EntityId::new()],
    };
    let decoded: ContextGap = serde_json::from_value(serde_json::to_value(&gap).unwrap()).unwrap();
    assert_eq!(decoded.competing_objects.len(), 2);
    assert!(!decoded.description.is_empty());
}
