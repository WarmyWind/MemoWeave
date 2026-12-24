//! Authored public-port contract fixtures. Not extraction quality or real user gestures.
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::UseScope;
use memoweave_procedures::*;
use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
fn at() -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339("2026-11-14T02:00:00Z")
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
fn reference() -> EvidenceRef {
    EvidenceRef {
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
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: 1,
        },
    }
}
fn draft() -> ProcedureDraft {
    let e = reference();
    ProcedureDraft {
        schema_version: 1,
        title: "阶段材料核对与草稿准备".into(),
        scope: MethodScope {
            project: None,
            audience: None,
            purpose: "根据本次输入准备待核对材料".into(),
        },
        parameters: vec![
            ParameterDefinition {
                key: "customer".into(),
                label: "本次客户".into(),
                value_type: ParameterType::Entity,
                required: true,
            },
            ParameterDefinition {
                key: "period".into(),
                label: "本次期间".into(),
                value_type: ParameterType::Period,
                required: true,
            },
            ParameterDefinition {
                key: "input_file".into(),
                label: "本次资料版本".into(),
                value_type: ParameterType::FileReference,
                required: true,
            },
        ],
        steps: vec![
            MethodStep {
                key: "review".into(),
                instruction: "核对本次客户、期间和输入资料".into(),
                inputs: vec!["customer".into(), "period".into(), "input_file".into()],
                outputs: vec!["checked_rows".into()],
                verification: "逐条核对原文及缺口，不把未确认数字写成已核实".into(),
                evidence: vec![e.clone()],
            },
            MethodStep {
                key: "draft".into(),
                instruction: "按核对结果准备草稿并保留待确认项".into(),
                inputs: vec!["checked_rows".into()],
                outputs: vec!["draft_document".into()],
                verification: "独立回读草稿；另行对外提交".into(),
                evidence: vec![e.clone()],
            },
        ],
        prerequisites: vec![MethodCondition {
            key: "current_inputs".into(),
            description: "已选择当前资料版本".into(),
            evidence: vec![e.clone()],
        }],
        exceptions: vec![MethodException {
            condition: "数字冲突".into(),
            response: "保留两版本并请求核对".into(),
            reason: None,
            evidence: vec![e],
        }],
        versions: vec![],
        unknowns: vec!["未观察到审批业务原因".into()],
        use_scope: UseScope::LongTerm,
    }
}
struct Resolver {
    allowed: AtomicBool,
    rows: Mutex<BTreeMap<String, ResolvedEvidence>>,
}
impl Resolver {
    fn new(draft: &ProcedureDraft) -> Self {
        let s = Self {
            allowed: AtomicBool::new(true),
            rows: Mutex::new(BTreeMap::new()),
        };
        for e in draft.references() {
            s.add(e.clone(), SourceKind::Screen, "显式编写的步骤来源".into());
        }
        s
    }
    fn add(&self, e: EvidenceRef, kind: SourceKind, text: String) {
        let value = ResolvedEvidence {
            reference: e.clone(),
            current_revision: e.source_revision.clone(),
            availability: SourceAvailability {
                raw: Availability::Available,
                transcript: Availability::Available,
                excerpt: Availability::Available,
                image: Availability::Available,
            },
            exact_text: Some(text),
            use_scope: UseScope::LongTerm,
            canonical_group: format!("explicit-contract:{}", e.source.idempotency_key()),
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: at() },
                captured_at: at(),
                received_at: at(),
                recorded_at: at(),
                valid: None,
                monotonic: None,
            },
            source_kind: kind,
        };
        self.rows
            .lock()
            .unwrap()
            .insert(e.source.idempotency_key(), value);
    }
}
impl EvidenceResolver for Resolver {
    fn resolve(
        &self,
        e: &EvidenceRef,
        scope: &UseScope,
    ) -> Result<ResolvedEvidence, IngestionError> {
        if !self.allowed.load(Ordering::Acquire) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        self.rows
            .lock()
            .unwrap()
            .get(&e.source.idempotency_key())
            .filter(|v| v.use_scope == *scope)
            .cloned()
            .ok_or(IngestionError::Unavailable(UnavailableReason::FileMissing))
    }
}
#[test]
fn single_observation_explanation_and_repetition_never_auto_confirm_method() {
    let d = draft();
    let resolver = Resolver::new(&d);
    let mut single = Procedure::candidate(d.clone(), at()).unwrap();
    assert_eq!(single.state, ProcedureState::Candidate);
    let r = single.revision.clone();
    single.request_review(&r, at()).unwrap();
    assert_eq!(single.state, ProcedureState::AwaitingReview);
    for _ in 0..100 {
        let repeated = Procedure::candidate(d.clone(), at()).unwrap();
        assert_eq!(repeated.state, ProcedureState::Candidate);
        assert!(repeated.confirmation.is_none());
    }
    let mut model = serde_json::to_value(&d).unwrap();
    model["state"] = serde_json::json!("confirmed");
    assert!(serde_json::from_value::<ProcedureDraft>(model).is_err());
    let e = reference();
    resolver.add(
        e.clone(),
        SourceKind::ImportedDocument,
        single.confirmation_text(),
    );
    let before = single.revision.clone();
    assert!(matches!(
        single.confirm(&before, e, &resolver, at()),
        Err(ProcedureError::ConfirmationRequired)
    ));
    assert_eq!(single.revision, before);
}
#[test]
fn confirmation_binds_exact_definition_current_source_and_revision_with_five_states() {
    let d = draft();
    let resolver = Resolver::new(&d);
    let mut p = Procedure::candidate(d, at()).unwrap();
    let id = p.revision.entity_id;
    let first = p.revision.clone();
    p.request_review(&first, at()).unwrap();
    let e = reference();
    resolver.add(e.clone(), SourceKind::UserCorrection, p.confirmation_text());
    let before = p.revision.clone();
    p.confirm(&before, e.clone(), &resolver, at()).unwrap();
    assert_eq!(p.state, ProcedureState::Confirmed);
    assert_eq!(p.revision.entity_id, id);
    p.validate(&resolver).unwrap();
    let mut altered = p.clone();
    altered.draft.title = "篡改后不能沿用已确认状态".into();
    assert!(altered.validate(&resolver).is_err());
    altered = p.clone();
    altered.confirmation = None;
    assert!(altered.validate(&resolver).is_err());
    assert!(matches!(
        p.require_revalidation(&first, at()),
        Err(ProcedureError::Stale)
    ));
    let r = p.revision.clone();
    p.require_revalidation(&r, at()).unwrap();
    assert_eq!(p.state, ProcedureState::NeedsRevalidation);
    assert!(p.confirmation.is_none());
    let r = p.revision.clone();
    assert!(p.confirm(&r, e, &resolver, at()).is_err());
    let e = reference();
    resolver.add(e.clone(), SourceKind::UserCorrection, p.confirmation_text());
    p.draft.title = "修正后的范围与步骤".into();
    assert!(p.confirm(&r, e, &resolver, at()).is_err());
    let e = reference();
    resolver.add(e.clone(), SourceKind::UserCorrection, p.confirmation_text());
    p.confirm(&r, e, &resolver, at()).unwrap();
    let r = p.revision.clone();
    p.disable(&r, at()).unwrap();
    assert_eq!(p.state, ProcedureState::Disabled);
    let r = p.revision.clone();
    assert!(p.request_review(&r, at()).is_err());
}
#[test]
fn stale_or_revoked_source_cannot_confirm_a_method() {
    let d = draft();
    let resolver = Resolver::new(&d);
    let mut p = Procedure::candidate(d, at()).unwrap();
    let e = reference();
    resolver.add(e.clone(), SourceKind::UserCorrection, p.confirmation_text());
    let r = p.revision.clone();
    resolver.allowed.store(false, Ordering::Release);
    assert!(matches!(
        p.confirm(&r, e.clone(), &resolver, at()),
        Err(ProcedureError::Unavailable)
    ));
    assert_eq!(p.revision, r);
    resolver.allowed.store(true, Ordering::Release);
    resolver
        .rows
        .lock()
        .unwrap()
        .get_mut(&e.source.idempotency_key())
        .unwrap()
        .current_revision
        .number += 1;
    assert!(p.confirm(&r, e, &resolver, at()).is_err());
    assert_eq!(p.revision, r);
}
#[test]
fn typed_variables_are_definitions_and_closed_shapes_cannot_carry_permissions() {
    let d = draft();
    d.validate().unwrap();
    let value = serde_json::to_value(&d).unwrap();
    assert_eq!(value["parameters"][0]["value_type"], "entity");
    assert_eq!(value["parameters"][1]["value_type"], "period");
    assert_eq!(value["parameters"][2]["value_type"], "file_reference");
    for field in ["default_value", "last_customer", "last_month", "last_path"] {
        let mut forged = value.clone();
        forged["parameters"][0][field] = serde_json::json!("previous fixture value");
        assert!(serde_json::from_value::<ProcedureDraft>(forged).is_err());
    }
    for field in [
        "read_roots",
        "write_roots",
        "network_permissions",
        "tools",
        "shell",
        "screen_coordinates",
    ] {
        let mut forged = value.clone();
        forged[field] = serde_json::json!(["C:/unapproved"]);
        assert!(serde_json::from_value::<ProcedureDraft>(forged).is_err());
    }
    let mut app = serde_json::json!({"procedure":reference().source_revision,"state":"applicable","parameters":[],"missing":[],"exceptions":[],"unknowns":[],"checked_at":at()});
    app["output_root"] = serde_json::json!("C:/unapproved");
    assert!(serde_json::from_value::<Applicability>(app).is_err());
}
#[test]
fn graph_order_evidence_bounds_and_unknown_exception_reasons_are_explicit() {
    let mut d = draft();
    assert!(d.exceptions[0].reason.is_none());
    assert_eq!(d.unknowns.len(), 1);
    d.validate().unwrap();
    d.steps.swap(0, 1);
    assert!(d.validate().is_err());
    d.steps.swap(0, 1);
    d.steps[0].evidence.clear();
    assert!(d.validate().is_err());
    let mut d = draft();
    d.parameters.push(d.parameters[0].clone());
    assert!(d.validate().is_err());
    let mut d = draft();
    d.steps[1].outputs = vec!["customer".into()];
    assert!(d.validate().is_err());
    let mut d = draft();
    d.steps[0].inputs.push("unknown_input".into());
    assert!(d.validate().is_err());
    let mut d = draft();
    d.steps[0].verification.clear();
    assert!(d.validate().is_err());
}

#[test]
fn bound_values_reject_malformed_numbers_periods_and_source_locators() {
    for value in [
        "", "-", "1.2.3", "1e9", "NaN", "1200元", "+1200", " 12", "1.",
    ] {
        assert!(
            ParameterValue::Decimal {
                value: value.into()
            }
            .validate()
            .is_err(),
            "{value}"
        );
    }
    for value in ["0", "-1200.50", "1200.50", "12345678901234567890.00001"] {
        ParameterValue::Decimal {
            value: value.into(),
        }
        .validate()
        .unwrap();
    }
    let start = at();
    let mut end = start.clone();
    end.utc -= chrono::Duration::days(1);
    assert!(
        ParameterValue::Period {
            value: TimeRange { start, end }
        }
        .validate()
        .is_err()
    );
    let mut e = reference();
    if let EvidenceLocator::Text { end_char, .. } = &mut e.locator {
        *end_char = 0;
    }
    assert!(
        ParameterValue::FileReference { value: e }
            .validate()
            .is_err()
    );
    let mut r = reference().source_revision;
    r.number = 0;
    assert!(
        ParameterValue::DocumentVersion { value: r }
            .validate()
            .is_err()
    );
}

fn confirmed_reuse() -> (Procedure, Resolver, ReuseRequest, ReuseAuthority) {
    let mut d = draft();
    d.steps[0].instruction = "核对${customer}在${period}的${input_file}".into();
    let resolver = Resolver::new(&d);
    let mut p = Procedure::candidate(d, at()).unwrap();
    let e = reference();
    resolver.add(e.clone(), SourceKind::UserCorrection, p.confirmation_text());
    let rev = p.revision.clone();
    p.confirm(&rev, e, &resolver, at()).unwrap();
    let file = reference();
    resolver.add(
        file.clone(),
        SourceKind::ImportedDocument,
        "本期新数据表".into(),
    );
    let mut end = at();
    end.utc += chrono::Duration::days(30);
    let mut expires = at();
    expires.utc += chrono::Duration::seconds(30);
    let request = ReuseRequest {
        expected_revision: p.revision.clone(),
        use_scope: UseScope::LongTerm,
        project: Some(EntityId::new()),
        audience: Some("本次新受众".into()),
        parameters: vec![
            BoundParameter {
                key: "customer".into(),
                value: ParameterValue::Entity {
                    value: EntityId::new(),
                },
            },
            BoundParameter {
                key: "period".into(),
                value: ParameterValue::Period {
                    value: TimeRange { start: at(), end },
                },
            },
            BoundParameter {
                key: "input_file".into(),
                value: ParameterValue::FileReference { value: file },
            },
        ],
        prerequisites: vec![ConditionCheck {
            key: "current_inputs".into(),
            truth: ConditionTruth::True,
        }],
        exceptions: vec![ConditionCheck {
            key: exception_key(0),
            truth: ConditionTruth::False,
        }],
        component_versions: BTreeMap::new(),
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        foreground_generation: 1,
        at: at(),
        expires_at: expires,
    };
    let authority = ReuseAuthority {
        now: at(),
        epochs: request.epochs.clone(),
        foreground_generation: 1,
    };
    (p, resolver, request, authority)
}
#[test]
fn current_customer_period_and_file_bindings_have_no_historical_values_or_permissions() {
    let (p, resolver, request, authority) = confirmed_reuse();
    let first = assess(&p, &request, &authority, &resolver).unwrap();
    assert!(matches!(first.state, ApplicabilityState::Applicable));
    let rendered = render_instruction(&p.draft.steps[0].instruction, &first.parameters).unwrap();
    assert!(rendered.contains(&serde_json::to_string(&request.parameters[0].value).unwrap()));
    let mut next = request.clone();
    next.project = Some(EntityId::new());
    next.audience = Some("换一个本次受众".into());
    next.parameters[0].value = ParameterValue::Entity {
        value: EntityId::new(),
    };
    if let ParameterValue::Period { value } = &mut next.parameters[1].value {
        value.start.utc += chrono::Duration::days(31);
        value.end.utc += chrono::Duration::days(31);
    }
    let new_file = reference();
    resolver.add(
        new_file.clone(),
        SourceKind::ImportedDocument,
        "另一期数据表".into(),
    );
    next.parameters[2].value = ParameterValue::FileReference { value: new_file };
    let second = assess(&p, &next, &authority, &resolver).unwrap();
    assert!(matches!(second.state, ApplicabilityState::Applicable));
    let rendered_new =
        render_instruction(&p.draft.steps[0].instruction, &second.parameters).unwrap();
    for previous in &request.parameters {
        assert!(!rendered_new.contains(&serde_json::to_string(&previous.value).unwrap()));
    }
    assert_ne!(rendered, rendered_new);
    assert!(render_instruction("${missing}", &second.parameters).is_err());
    assert!(render_instruction("${broken", &second.parameters).is_err());
}
#[test]
fn missing_inputs_unknown_conditions_and_real_exception_stop_primary_method_path() {
    let (p, resolver, request, authority) = confirmed_reuse();
    for case in [
        "missing_file",
        "false_prerequisite",
        "unknown_prerequisite",
        "triggered_exception",
        "unchecked_exception",
    ] {
        let mut current = request.clone();
        match case {
            "missing_file" => {
                current.parameters.pop();
            }
            "false_prerequisite" => current.prerequisites[0].truth = ConditionTruth::False,
            "unknown_prerequisite" => current.prerequisites[0].truth = ConditionTruth::Unknown,
            "triggered_exception" => current.exceptions[0].truth = ConditionTruth::True,
            _ => current.exceptions.clear(),
        }
        let result = assess(&p, &current, &authority, &resolver).unwrap();
        assert!(
            matches!(result.state, ApplicabilityState::NeedsClarification),
            "{case}"
        );
        if case == "triggered_exception" {
            assert!(result.exceptions[0].contains("保留两版本"));
        } else {
            assert!(!result.missing.is_empty());
        }
    }
    let mut wrong = request.clone();
    wrong.parameters[0].value = ParameterValue::Text {
        value: "不能用名称绕过实体类型".into(),
    };
    assert!(assess(&p, &wrong, &authority, &resolver).is_err());
}
#[test]
fn version_scope_disable_and_context_generation_changes_never_reuse_old_ready_result() {
    let (mut p, resolver, request, authority) = confirmed_reuse();
    // Bind a new definition with an actual version constraint, then confirm it.
    let current = p.revision.clone();
    p.require_revalidation(&current, at()).unwrap();
    p.draft.versions.push(VersionConstraint {
        component: "material_template".into(),
        version: "v1".into(),
        evidence: p.draft.steps[0].evidence.clone(),
    });
    let proof = reference();
    resolver.add(
        proof.clone(),
        SourceKind::UserCorrection,
        p.confirmation_text(),
    );
    let revision = p.revision.clone();
    p.confirm(&revision, proof, &resolver, at()).unwrap();
    let mut current = request.clone();
    current.expected_revision = p.revision.clone();
    assert!(matches!(
        assess(&p, &current, &authority, &resolver).unwrap().state,
        ApplicabilityState::NeedsRevalidation
    ));
    current
        .component_versions
        .insert("material_template".into(), "v1".into());
    assert!(matches!(
        assess(&p, &current, &authority, &resolver).unwrap().state,
        ApplicabilityState::Applicable
    ));
    current
        .component_versions
        .insert("material_template".into(), "v2".into());
    assert!(matches!(
        assess(&p, &current, &authority, &resolver).unwrap().state,
        ApplicabilityState::NeedsRevalidation
    ));
    let mut changed = authority.clone();
    changed.foreground_generation += 1;
    assert!(assess(&p, &current, &changed, &resolver).is_err());
    changed = authority.clone();
    changed.epochs.policy += 1;
    assert!(assess(&p, &current, &changed, &resolver).is_err());
    changed = authority.clone();
    changed.now.utc += chrono::Duration::seconds(30);
    assert!(assess(&p, &current, &changed, &resolver).is_err());
    let revision = p.revision.clone();
    p.disable(&revision, at()).unwrap();
    current.expected_revision = p.revision.clone();
    assert!(matches!(
        assess(&p, &current, &authority, &resolver).unwrap().state,
        ApplicabilityState::Unavailable
    ));
}

#[test]
fn method_context_is_source_scoped_and_only_ready_bindings_include_current_steps() {
    use memoweave_domain::ports::*;
    use std::sync::Arc;
    let (p, resolver, reuse, authority) = confirmed_reuse();
    let mut sources = p
        .draft
        .references()
        .iter()
        .map(|e| e.source.clone())
        .collect::<Vec<_>>();
    sources.push(p.confirmation.as_ref().unwrap().reference.source.clone());
    for p in &reuse.parameters {
        if let ParameterValue::FileReference { value } = &p.value {
            sources.push(value.source.clone());
        }
    }
    let request = ContextRequest {
        query: "准备本次阶段资料".into(),
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: reuse.epochs.clone(),
            allowed_sources: sources,
            purpose: "explicit-method-context-fixture".into(),
        },
        period: None,
        token_budget: 10000,
    };
    let state = Arc::new(Mutex::new(MethodContextBinding {
        procedure: p,
        request: reuse,
        authority,
    }));
    let current = state.clone();
    let provider = ProcedureContextContributor::new(
        Arc::new(resolver),
        Arc::new(move |_| Ok(Some(current.lock().unwrap().clone()))),
    );
    let result = provider.contribute(&request).unwrap();
    assert_eq!(result.len(), 1);
    let body: serde_json::Value = serde_json::from_str(&result[0].text).unwrap();
    assert_eq!(body["applicability"]["state"], "applicable");
    assert_eq!(body["steps"].as_array().unwrap().len(), 2);
    assert_eq!(
        body["execution_authority"],
        "requires_separate_policy_and_execution_scope"
    );
    let mut denied = request.clone();
    denied.scope.allowed_sources.clear();
    assert!(provider.contribute(&denied).is_err());
    state.lock().unwrap().request.exceptions[0].truth = ConditionTruth::True;
    let result = provider.contribute(&request).unwrap();
    let body: serde_json::Value = serde_json::from_str(&result[0].text).unwrap();
    assert_eq!(body["applicability"]["state"], "needs_clarification");
    assert!(body["steps"].as_array().unwrap().is_empty());
    assert!(result[0].uncertainty.is_some());
    let mut small = request;
    small.token_budget = 30;
    assert!(provider.contribute(&small).is_err());
}
#[test]
fn method_disabled_during_contribution_cannot_return_previously_ready_step_body() {
    use memoweave_domain::ports::*;
    use std::sync::{Arc, atomic::AtomicUsize};
    let (p, resolver, reuse, authority) = confirmed_reuse();
    let mut sources = p
        .draft
        .references()
        .iter()
        .map(|e| e.source.clone())
        .collect::<Vec<_>>();
    sources.push(p.confirmation.as_ref().unwrap().reference.source.clone());
    for p in &reuse.parameters {
        if let ParameterValue::FileReference { value } = &p.value {
            sources.push(value.source.clone());
        }
    }
    let request = ContextRequest {
        query: "准备本次阶段资料".into(),
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: reuse.epochs.clone(),
            allowed_sources: sources,
            purpose: "explicit-method-context-fixture".into(),
        },
        period: None,
        token_budget: 10000,
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let call = calls.clone();
    let binding = MethodContextBinding {
        procedure: p,
        request: reuse,
        authority,
    };
    let provider = ProcedureContextContributor::new(
        Arc::new(resolver),
        Arc::new(move |_| {
            let mut current = binding.clone();
            if call.fetch_add(1, Ordering::SeqCst) > 0 {
                current.procedure.state = ProcedureState::Disabled;
            }
            Ok(Some(current))
        }),
    );
    assert!(provider.contribute(&request).is_err());
}
