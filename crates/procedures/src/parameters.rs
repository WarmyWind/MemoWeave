//! Bind only the current Root context; historical example values are never a fallback.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::EvidenceResolver;
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionTruth {
    True,
    False,
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConditionCheck {
    pub key: String,
    pub truth: ConditionTruth,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReuseRequest {
    pub expected_revision: RevisionRef,
    pub use_scope: UseScope,
    pub project: Option<EntityId>,
    pub audience: Option<String>,
    pub parameters: Vec<BoundParameter>,
    pub prerequisites: Vec<ConditionCheck>,
    pub exceptions: Vec<ConditionCheck>,
    pub component_versions: BTreeMap<String, String>,
    pub epochs: Epochs,
    pub foreground_generation: u64,
    pub at: TimeMark,
    pub expires_at: TimeMark,
}
#[derive(Debug, Clone)]
pub struct ReuseAuthority {
    pub now: TimeMark,
    pub epochs: Epochs,
    pub foreground_generation: u64,
}
fn checks(input: &[ConditionCheck]) -> Result<BTreeMap<&str, &ConditionTruth>, ProcedureError> {
    if input.len() > 32 {
        return Err(ProcedureError::Invalid);
    }
    let mut output = BTreeMap::new();
    for c in input {
        if c.key.is_empty() || c.key.len() > 64 || output.insert(c.key.as_str(), &c.truth).is_some()
        {
            return Err(ProcedureError::Invalid);
        }
    }
    Ok(output)
}
pub fn exception_key(index: usize) -> String {
    format!("exception_{index}")
}
pub fn assess(
    procedure: &Procedure,
    request: &ReuseRequest,
    authority: &ReuseAuthority,
    resolver: &dyn EvidenceResolver,
) -> Result<Applicability, ProcedureError> {
    assess_with_file_scopes(procedure, request, authority, resolver, &[])
}

pub(crate) fn assess_with_file_scopes(
    procedure: &Procedure,
    request: &ReuseRequest,
    authority: &ReuseAuthority,
    resolver: &dyn EvidenceResolver,
    file_scopes: &[(SourceRef, UseScope)],
) -> Result<Applicability, ProcedureError> {
    if request.expected_revision != procedure.revision {
        return Err(ProcedureError::Stale);
    }
    if request.epochs != authority.epochs
        || request.foreground_generation != authority.foreground_generation
        || request.use_scope != procedure.draft.use_scope
        || request.epochs.validate().is_err()
        || authority.now.validate().is_err()
        || request.at.validate().is_err()
        || request.expires_at.validate().is_err()
        || request.at.utc > authority.now.utc
        || request.expires_at.utc <= authority.now.utc
        || request.expires_at.utc <= request.at.utc
        || request.expires_at.utc - request.at.utc > chrono::Duration::seconds(30)
        || request.parameters.len() > 32
        || request.component_versions.len() > 32
    {
        return Err(ProcedureError::Unavailable);
    }
    if procedure.state == ProcedureState::Disabled {
        return Ok(Applicability {
            procedure: procedure.revision.clone(),
            state: ApplicabilityState::Unavailable,
            parameters: vec![],
            missing: vec![],
            exceptions: vec![],
            unknowns: vec!["方法已停用".into()],
            checked_at: authority.now.clone(),
        });
    }
    if procedure.state != ProcedureState::Confirmed {
        return Ok(Applicability {
            procedure: procedure.revision.clone(),
            state: ApplicabilityState::NeedsRevalidation,
            parameters: vec![],
            missing: vec![],
            exceptions: vec![],
            unknowns: vec!["方法尚未确认或需重验".into()],
            checked_at: authority.now.clone(),
        });
    }
    // Current source and definition-bound user confirmation are mandatory.
    procedure.validate(resolver)?;
    let mut missing = Vec::new();
    let mut unknowns = procedure.draft.unknowns.clone();
    let mut exceptional = Vec::new();
    if procedure
        .draft
        .scope
        .project
        .is_some_and(|project| Some(project) != request.project)
    {
        missing.push("方法项目范围与本次项目不同".into())
    }
    if procedure
        .draft
        .scope
        .audience
        .as_ref()
        .is_some_and(|audience| Some(audience) != request.audience.as_ref())
    {
        missing.push("方法受众与本次受众不同".into())
    }
    let definitions = procedure
        .draft
        .parameters
        .iter()
        .map(|p| (p.key.as_str(), p))
        .collect::<BTreeMap<_, _>>();
    let mut values = BTreeMap::new();
    for value in &request.parameters {
        value.value.validate()?;
        let definition = definitions
            .get(value.key.as_str())
            .ok_or(ProcedureError::Invalid)?;
        if definition.value_type != value.value.value_type()
            || values.insert(value.key.as_str(), &value.value).is_some()
        {
            return Err(ProcedureError::Invalid);
        }
        if let ParameterValue::FileReference { value: reference } = &value.value {
            let scope = if request.use_scope == UseScope::LongTerm {
                file_scopes
                    .iter()
                    .find(|(source, _)| *source == reference.source)
                    .map_or(&request.use_scope, |(_, scope)| scope)
            } else {
                &request.use_scope
            };
            let resolved = resolver
                .resolve(reference, scope)
                .map_err(|_| ProcedureError::Unavailable)?;
            if resolved.current_revision != reference.source_revision {
                return Err(ProcedureError::Stale);
            }
        }
    }
    for definition in &procedure.draft.parameters {
        if definition.required && !values.contains_key(definition.key.as_str()) {
            missing.push(format!("缺少本次参数：{}", definition.label))
        }
    }
    let prerequisites = checks(&request.prerequisites)?;
    let expected = procedure
        .draft
        .prerequisites
        .iter()
        .map(|c| c.key.as_str())
        .collect::<BTreeSet<_>>();
    if prerequisites.keys().any(|k| !expected.contains(k)) {
        return Err(ProcedureError::Invalid);
    }
    for condition in &procedure.draft.prerequisites {
        match prerequisites.get(condition.key.as_str()).copied() {
            Some(ConditionTruth::True) => {}
            Some(ConditionTruth::False) => {
                missing.push(format!("前提未满足：{}", condition.description))
            }
            _ => missing.push(format!("前提尚未核对：{}", condition.description)),
        }
    }
    let exception_checks = checks(&request.exceptions)?;
    let keys = (0..procedure.draft.exceptions.len())
        .map(exception_key)
        .collect::<BTreeSet<_>>();
    if exception_checks.keys().any(|key| !keys.contains(*key)) {
        return Err(ProcedureError::Invalid);
    }
    for (index, exception) in procedure.draft.exceptions.iter().enumerate() {
        match exception_checks.get(exception_key(index).as_str()).copied() {
            Some(ConditionTruth::False) => {}
            Some(ConditionTruth::True) => {
                exceptional.push(format!("{}：{}", exception.condition, exception.response))
            }
            _ => missing.push(format!("例外尚未核对：{}", exception.condition)),
        }
    }
    let mut version_changed = false;
    for version in &procedure.draft.versions {
        if request.component_versions.get(&version.component) != Some(&version.version) {
            version_changed = true;
            unknowns.push(format!("{}版本缺失或变化，方法需要重验", version.component))
        }
    }
    let state = if version_changed {
        ApplicabilityState::NeedsRevalidation
    } else if !missing.is_empty() || !exceptional.is_empty() {
        ApplicabilityState::NeedsClarification
    } else {
        ApplicabilityState::Applicable
    };
    Ok(Applicability {
        procedure: procedure.revision.clone(),
        state,
        parameters: request.parameters.clone(),
        missing,
        exceptions: exceptional,
        unknowns,
        checked_at: authority.now.clone(),
    })
}
/// Literal `${parameter}` expansion for the context display. Never evaluates
/// code, opens a file or resolves a path. Values retain their typed JSON shape.
pub fn render_instruction(
    template: &str,
    parameters: &[BoundParameter],
) -> Result<String, ProcedureError> {
    if template.len() > 4096 || parameters.len() > 32 {
        return Err(ProcedureError::Invalid);
    }
    let mut values = BTreeMap::new();
    for p in parameters {
        p.value.validate()?;
        if values.insert(p.key.as_str(), &p.value).is_some() {
            return Err(ProcedureError::Invalid);
        }
    }
    let mut output = String::new();
    let mut tail = template;
    while let Some(position) = tail.find("${") {
        output.push_str(&tail[..position]);
        let rest = &tail[position + 2..];
        let end = rest.find('}').ok_or(ProcedureError::Invalid)?;
        let value = values
            .get(&rest[..end])
            .ok_or(ProcedureError::Unavailable)?;
        output.push_str(&serde_json::to_string(value).map_err(|_| ProcedureError::Invalid)?);
        tail = &rest[end + 1..];
        if output.len() > 32768 {
            return Err(ProcedureError::Invalid);
        }
    }
    output.push_str(tail);
    if output.len() > 32768 {
        return Err(ProcedureError::Invalid);
    }
    Ok(output)
}
