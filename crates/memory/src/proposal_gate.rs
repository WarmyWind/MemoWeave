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
    if matches!(field, "amount" | "budget" | "cost") {
        if !literal(value, raw)
            || ["至少", "至多", "超过", "不超过", "约", "大概", "可能"]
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
        return boundary(before)
            && boundary(after)
            && ["元", "¥", "￥", "CNY"]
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
