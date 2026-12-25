//! Conservative adoption checks. Schema-valid model output is still only a proposal.
use crate::repository::proposal_hash;
use crate::*;
use memoweave_domain::calendar::*;
use memoweave_domain::*;
use memoweave_ingestion::ResolvedEvidence;
use serde_json::Value;
use std::collections::BTreeSet;

fn positive(quote: &str, markers: &[&str]) -> bool {
    ![
        "尚未",
        "还未",
        "没有",
        "不是",
        "不需要",
        "无需",
        "不用",
        "请勿",
        "未完成",
        "未交付",
        "未提交",
        "未发送",
        "计划",
        "准备",
        "如果",
        "可能",
        "建议",
        "是否",
        "待确认",
        "草稿",
        "大概",
    ]
    .iter()
    .any(|word| quote.contains(word))
        && markers.iter().any(|word| quote.contains(word))
}
fn literal(value: &Value, raw: &str) -> bool {
    match value {
        Value::String(value) => value == raw,
        Value::Number(value) => value.to_string() == raw,
        Value::Array(values) => values
            .iter()
            .all(|v| v.as_str().is_some_and(|v| raw.contains(v))),
        _ => false,
    }
}
pub(crate) fn semantic(
    field: &str,
    value: &Value,
    witness: &FieldWitness,
    resolved: &ResolvedEvidence,
) -> bool {
    let quote = &witness.exact_quote;
    let raw = witness.literal_value.as_deref().unwrap_or("");
    if raw.is_empty() || !quote.contains(raw) {
        return false;
    }
    if matches!(field, "deadline" | "due_date" | "due_at") {
        let deadline_context = [
            "截止",
            "交给",
            "提交",
            "交付",
            "到期",
            "完成",
            "日前",
            "之前",
            "周五前",
            "周一前",
            "周二前",
            "周三前",
            "周四前",
            "周六前",
            "周日前",
        ]
        .iter()
        .any(|word| quote.contains(word));
        return deadline_context
            && resolve_calendar(
                raw,
                &resolved.time.occurred,
                &resolved.time.captured_at.original_timezone,
            )
            .primary_value()
                == *value;
    }
    if matches!(
        field,
        "completed" | "delivered" | "accepted" | "is_assignment"
    ) {
        let Some(value) = value.as_bool() else {
            return false;
        };
        let markers = match field {
            "completed" => &["已完成", "已经完成", "完成了", "核对完成", "完成核对"][..],
            "delivered" => &["已交付", "已提交", "已发送", "已发给", "交给了"][..],
            "accepted" => &["已验收", "验收通过"][..],
            _ => &[
                "请你",
                "请负责",
                "请您",
                "请完成",
                "交给你",
                "由你负责",
                "负责",
            ][..],
        };
        return if value {
            positive(quote, markers)
        } else {
            match field {
                "completed" | "delivered" | "accepted" => [
                    "尚未",
                    "还未",
                    "未完成",
                    "未交付",
                    "未提交",
                    "未验收",
                    "未发送",
                    "没有完成",
                    "没有交付",
                    "计划",
                    "准备",
                ]
                .iter()
                .any(|word| quote.contains(word)),
                _ => ["建议", "如果", "不是交办", "不需要", "无需"]
                    .iter()
                    .any(|word| quote.contains(word)),
            }
        };
    }
    if matches!(
        field,
        "amount"
            | "budget"
            | "cost"
            | "metric"
            | "value"
            | "rate"
            | "ratio"
            | "count"
            | "threshold"
            | "target"
            | "quantity"
            | "duration"
    ) {
        if !literal(value, raw) {
            return false;
        }
        let is_currency_field = matches!(field, "amount" | "budget" | "cost");
        if is_currency_field
            && ["大概", "可能", "或许"]
                .iter()
                .any(|word| quote.contains(word))
        {
            return false;
        }
        let Some(position) = quote.find(raw) else {
            return false;
        };
        let before = quote[..position].chars().next_back();
        let after = quote[position + raw.len()..].chars().next();
        let boundary = |c: Option<char>| c.is_none_or(|c| !c.is_ascii_digit() && c != '.');
        if raw.as_bytes().first().is_some_and(u8::is_ascii_digit) && !boundary(before) {
            return false;
        }
        if raw.as_bytes().last().is_some_and(u8::is_ascii_digit) && !boundary(after) {
            return false;
        }
        if !is_currency_field {
            return true;
        }
        const OPEN_METRIC_OR_CURRENCY_CUES: &[&str] = &[
            "元", "万", "亿", "¥", "￥", "CNY", "RMB", "USD", "$", "%", "％", "人", "天", "日",
            "单", "笔", "件", "条", "次", "小时", "个", "家", "台", "月", "年", "分", "倍", "约",
            "超过", "不超过", "至少", "至多", "以上", "以下", "以内",
        ];
        return OPEN_METRIC_OR_CURRENCY_CUES
            .iter()
            .any(|word| quote.contains(word));
    }
    if matches!(field, "stage" | "status" | "action") {
        if value == "completed" {
            return positive(
                quote,
                &["已完成", "已经完成", "完成了", "完成核对", "核对完成"],
            );
        }
        if value == "delivered" {
            return positive(quote, &["已交付", "已提交", "已发送", "已发给"]);
        }
        let aliases: &[&str] = match value.as_str().unwrap_or("") {
            "planned" => &["计划", "准备", "打算"],
            "assigned" => &["交办", "请你", "负责"],
            "in_progress" => &["正在", "进行中", "处理中"],
            "draft_created" => &["生成草稿", "写了草稿", "保存草稿", "草稿已保存"],
            "saved_copy" => &["保存副本", "另存副本"],
            "claimed_delivered" => &["已交付", "已提交", "已发给", "已发送", "已交给"],
            _ => &[],
        };
        return literal(value, raw) || aliases.iter().any(|word| raw.contains(word));
    }
    literal(value, raw)
}
impl MemoryRepository {
    pub fn submit_model(
        &self,
        proposal: MemoryProposal,
        trusted_model_identity: &str,
        known_at: TimeMark,
    ) -> Result<ClaimRevision, MemoryError> {
        self.submit_model_guarded(proposal, trusted_model_identity, known_at, &|| true)
    }
    /// A native job must still own its current source/configuration at commit.
    pub fn submit_model_guarded(
        &self,
        mut proposal: MemoryProposal,
        trusted_model_identity: &str,
        known_at: TimeMark,
        guard: &dyn Fn() -> bool,
    ) -> Result<ClaimRevision, MemoryError> {
        if !guard() {
            return Err(MemoryError::Unavailable);
        }
        if proposal.candidate.predicate == RULE_PREDICATE {
            return Err(MemoryError::ReviewRequired);
        }
        if trusted_model_identity.is_empty()
            || proposal.producer_identity != trusted_model_identity
            || proposal.candidate.origin != AssertionOrigin::ModelSuggestion
            || proposal.candidate.confirmed_by_user
            || !proposal.candidate.verifications.is_empty()
        {
            return Err(MemoryError::Invalid);
        }
        proposal.candidate.validate()?;
        let raw_hash = proposal_hash(&proposal)?;
        if let Some(existing) = self.replay_proposal(&proposal, &raw_hash)? {
            return if guard() {
                Ok(existing)
            } else {
                Err(MemoryError::Unavailable)
            };
        }
        let new_fields = proposal.candidate.fields.clone();
        if new_fields.values().any(|value| {
            value
                .as_str()
                .is_some_and(|value| matches!(value, "verified_delivered" | "verified_accepted"))
        }) {
            return Err(MemoryError::Unsupported("verification_scope".into()));
        }
        let mut resolved_witnesses = vec![];
        for witness in &proposal.witnesses {
            if !proposal
                .input_revisions
                .contains(&witness.evidence.source_revision)
            {
                return Err(MemoryError::Conflict);
            }
            let resolved = self
                .evidence
                .resolve(&witness.evidence, &proposal.candidate.use_scope)
                .map_err(|_| MemoryError::Unavailable)?;
            if resolved.current_revision != witness.evidence.source_revision
                || resolved.exact_text.as_deref() != Some(witness.exact_quote.as_str())
            {
                return Err(MemoryError::Conflict);
            }
            resolved_witnesses.push((witness.clone(), resolved));
        }
        for (field, value) in &new_fields {
            if !resolved_witnesses
                .iter()
                .any(|(w, r)| w.field == *field && semantic(field, value, w, r))
            {
                return Err(MemoryError::Unsupported(field.clone()));
            }
        }
        // Important entity links need a name/alias in the actual quoted context.
        for (field, id, kind) in [
            (
                "project",
                proposal.candidate.project,
                Some(EntityKind::Project),
            ),
            ("subject", proposal.candidate.subject, None),
        ] {
            if let Some(id) = id {
                let entry = self.resolve_entity(id)?;
                if kind.is_some_and(|kind| entry.entity.kind != kind)
                    || !resolved_witnesses.iter().any(|(w, _)| {
                        std::iter::once(&entry.entity.name)
                            .chain(&entry.entity.aliases)
                            .any(|name| !name.is_empty() && w.exact_quote.contains(name))
                    })
                {
                    return Err(MemoryError::Unsupported(field.into()));
                }
            }
        }
        if let BusinessValidity::Known { from, .. } = &proposal.candidate.valid {
            let anchored =
                resolved_witnesses
                    .iter()
                    .any(|(_, resolved)| match &resolved.time.occurred {
                        OccurrenceTime::Known { at } => at.utc == from.utc,
                        OccurrenceTime::Interval { range } => {
                            range.start.utc <= from.utc && from.utc <= range.end.utc
                        }
                        OccurrenceTime::Unknown { .. } => false,
                    });
            if !anchored {
                return Err(MemoryError::Unsupported("valid_time".into()));
            }
        }
        if let Some(expected) = &proposal.expected_revision {
            if self.head_revision(expected.entity_id, &proposal.candidate.use_scope)? != *expected {
                return Err(MemoryError::Conflict);
            }
            let target = if proposal.kind == ProposalKind::CorrectObservation {
                proposal.corrects.as_ref().unwrap_or(expected)
            } else {
                expected
            };
            let old = self.load(target, &proposal.candidate.use_scope)?;
            if proposal.candidate.subject.is_some()
                && proposal.candidate.subject != old.claim.body.subject
                || proposal.candidate.project.is_some()
                    && proposal.candidate.project != old.claim.body.project
            {
                return Err(MemoryError::ReviewRequired);
            }
            if matches!(
                proposal.kind,
                ProposalKind::CorrectObservation | ProposalKind::Supplement
            ) && proposal.candidate.valid != old.claim.body.valid
            {
                return Err(MemoryError::ReviewRequired);
            }
            for (field, value) in &new_fields {
                if old
                    .claim
                    .body
                    .fields
                    .get(field)
                    .is_some_and(|old| old != value)
                    && old
                        .claim
                        .field_states
                        .get(field)
                        .is_some_and(|state| state.confirmed_by_user)
                {
                    let business_change = proposal.kind == ProposalKind::BusinessChange
                        && resolved_witnesses.iter().any(|(w, _)| {
                            w.field == *field
                                && [
                                    "改为",
                                    "改到",
                                    "改成",
                                    "调整为",
                                    "延期至",
                                    "提前到",
                                    "推迟到",
                                ]
                                .iter()
                                .any(|word| w.exact_quote.contains(word))
                        });
                    if !business_change && proposal.kind != ProposalKind::Conflict {
                        return Err(MemoryError::ReviewRequired);
                    }
                }
            }
            for (field, value) in old.claim.body.fields {
                if !new_fields.contains_key(&field) {
                    proposal.candidate.fields.insert(field.clone(), value);
                    proposal
                        .witnesses
                        .extend(old.witnesses.iter().filter(|w| w.field == field).cloned());
                }
            }
            proposal.candidate.project = proposal.candidate.project.or(old.claim.body.project);
            proposal.candidate.subject = proposal.candidate.subject.or(old.claim.body.subject);
        }
        let mut seen = BTreeSet::new();
        proposal.candidate.evidence = proposal
            .witnesses
            .iter()
            .filter_map(|w| {
                let key = serde_json::to_string(&w.evidence).ok()?;
                seen.insert(key).then_some(w.evidence.clone())
            })
            .collect();
        if proposal.kind == ProposalKind::Conflict {
            return self.insert_conflict_guarded(proposal, known_at, &raw_hash, guard);
        }
        self.apply_verified_guarded(proposal, known_at, &raw_hash, guard)
    }
}

#[cfg(test)]
mod phase6_open_metric_tests {
    use super::*;
    use memoweave_ingestion::*;
    use memoweave_policy::UseScope;
    use serde_json::json;

    fn resolved_stub(quote: &str) -> ResolvedEvidence {
        let now = TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let rev = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        let ev_ref = EvidenceRef {
            source: SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            },
            source_revision: rev.clone(),
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: quote.chars().count() as u32,
            },
        };
        ResolvedEvidence {
            reference: ev_ref,
            current_revision: rev,
            availability: SourceAvailability {
                raw: Availability::Available,
                transcript: Availability::Unavailable {
                    reason: UnavailableReason::NotCollected,
                },
                excerpt: Availability::Available,
                image: Availability::Unavailable {
                    reason: UnavailableReason::NotCollected,
                },
            },
            exact_text: Some(quote.to_owned()),
            use_scope: UseScope::LongTerm,
            canonical_group: "test".into(),
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: now.clone() },
                captured_at: now.clone(),
                received_at: now.clone(),
                recorded_at: now,
                valid: None,
                monotonic: None,
            },
            source_kind: SourceKind::ImportedDocument,
        }
    }

    fn witness_for(field: &str, quote: &str, literal_value: &str) -> FieldWitness {
        FieldWitness {
            field: field.into(),
            evidence: EvidenceRef {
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
                    unit: DocumentUnit::Text,
                    start_char: 0,
                    end_char: quote.chars().count() as u32,
                },
            },
            exact_quote: quote.into(),
            literal_value: Some(literal_value.into()),
        }
    }

    #[test]
    fn phase6_supports_open_operational_metrics_and_ranges_without_currency_lock_in() {
        let valid_cases = [
            ("amount", "专项成本压降目标约 15%。", "15", json!("15")),
            ("amount", "跨部门审批周期不超过 3 天。", "3", json!("3")),
            ("amount", "本周待复核工单超过 120 单。", "120", json!("120")),
            ("amount", "核心值班团队至少 6 人。", "6", json!("6")),
            ("budget", "项目核定预算约 180 万元。", "180", json!("180")),
            ("metric", "月度投诉处理及时率达到 98.6%。", "98.6%", json!("98.6%")),
            ("threshold", "异常单笔阈值不超过 5000 元。", "5000", json!("5000")),
            ("duration", "全量切换停机窗口控制在 15 分钟内。", "15", json!("15")),
        ];
        for (field, quote, raw, val) in valid_cases {
            let w = witness_for(field, quote, raw);
            let r = resolved_stub(quote);
            assert!(
                semantic(field, &val, &w, &r),
                "expected open operational metric to pass: field={field} quote={quote} raw={raw}"
            );
        }

        // Exact numeric boundary (both leading & trailing edges, even with units) & speculation guards remain enforced!
        let trunc_q = "预算100.00元。";
        assert!(!semantic(
            "budget",
            &json!("100"),
            &witness_for("budget", trunc_q, "100"),
            &resolved_stub(trunc_q),
        ));
        let prefix_unit_q = "月度及时率 198.6%。";
        assert!(
            !semantic(
                "metric",
                &json!("98.6%"),
                &witness_for("metric", prefix_unit_q, "98.6%"),
                &resolved_stub(prefix_unit_q),
            ),
            "leading digit boundary must reject matching 98.6% inside 198.6%"
        );
        let prefix_day_q = "交付周期 215天。";
        assert!(
            !semantic(
                "amount",
                &json!("15天"),
                &witness_for("amount", prefix_day_q, "15天"),
                &resolved_stub(prefix_day_q),
            ),
            "leading digit boundary must reject matching 15天 inside 215天"
        );
        let suffix_curr_q = "预算 ¥100.50。";
        assert!(
            !semantic(
                "budget",
                &json!("¥100"),
                &witness_for("budget", suffix_curr_q, "¥100"),
                &resolved_stub(suffix_curr_q),
            ),
            "trailing digit boundary must reject matching ¥100 inside ¥100.50"
        );
        let spec_q = "预算可能 200 万元。";
        assert!(!semantic(
            "budget",
            &json!("200"),
            &witness_for("budget", spec_q, "200"),
            &resolved_stub(spec_q),
        ));
    }
}
