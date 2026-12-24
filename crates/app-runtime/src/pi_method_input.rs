//! An explicit desktop submission binds facts to a previously offered method.
use crate::{pi_documents::PiDocuments, pi_query::PiQueryServices};
use memoweave_desktop::*;
use memoweave_domain::{ports::*, *};
use memoweave_policy::UseScope;
use memoweave_procedures::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(crate) struct AppliedMethod {
    pub option: BuiltinMethodOption,
    pub revision: RevisionRef,
    pub title: String,
    pub ready: bool,
    pub epochs: Epochs,
    pub context: Value,
    pub evidence: Vec<memoweave_ingestion::EvidenceRef>,
    pub entities: Vec<RevisionRef>,
    pub missing_file_checked_at: Option<TimeMark>,
    pub project: Option<EntityId>,
}

pub(crate) fn stale() -> UiError {
    error(
        "builtin_method_changed",
        "已确认方法或本次资料已变化，请重新选择。",
    )
}

fn invalid() -> UiError {
    error(
        "builtin_method_input_invalid",
        "请核对本次方法的参数、前提和例外。",
    )
}

fn check_inputs(rows: &[BuiltinMethodCheck]) -> Vec<ConditionCheck> {
    rows.iter()
        .map(|row| ConditionCheck {
            key: row.key.clone(),
            truth: if row.confirmed {
                ConditionTruth::True
            } else {
                ConditionTruth::False
            },
        })
        .collect()
}

pub(crate) fn prepare(
    service: &PiQueryServices,
    documents: &PiDocuments,
    method: ConfirmedMethod,
    option: BuiltinMethodOption,
    input: &BuiltinMethodInput,
    authority: ReuseAuthority,
) -> Result<AppliedMethod, UiError> {
    if input.parameters.len() > 32
        || input.prerequisites.len() > 32
        || input.exceptions.len() > 32
        || input.component_versions.len() > 32
        || input.audience.as_ref().is_some_and(|value| {
            value.trim().is_empty() || value.len() > 256 || value.contains('\0')
        })
    {
        return Err(invalid());
    }
    let procedure = method.procedure;
    if input.component_versions.iter().any(|(name, value)| {
        !procedure
            .draft
            .versions
            .iter()
            .any(|v| v.component == *name)
            || value.trim().is_empty()
            || value.len() > 128
            || value.contains('\0')
    }) {
        return Err(invalid());
    }
    let mut entities = BTreeMap::new();
    if let Some(project) = input.project {
        service
            .projects
            .project_label(project)
            .map_err(|_| stale())?;
        let resolved = service.memory.entity(project).map_err(|_| stale())?;
        entities.insert(project, (resolved.entity.name, resolved.revision));
    }
    let mut parameters = Vec::new();
    let mut files = Vec::new();
    let mut file_scopes = Vec::new();
    for binding in &input.parameters {
        let parameter = procedure
            .draft
            .parameters
            .iter()
            .find(|parameter| parameter.key == binding.key)
            .ok_or_else(invalid)?;
        use BuiltinMethodValueKind as Input;
        let value = match (&parameter.value_type, &binding.value) {
            (ParameterType::Text, Input::Text { value }) => ParameterValue::Text {
                value: value.clone(),
            },
            (ParameterType::Audience, Input::Text { value }) => ParameterValue::Audience {
                value: value.clone(),
            },
            (ParameterType::Decimal, Input::Text { value }) => ParameterValue::Decimal {
                value: value.clone(),
            },
            (ParameterType::Integer, Input::Text { value }) => ParameterValue::Integer {
                value: value.parse().map_err(|_| invalid())?,
            },
            (ParameterType::Boolean, Input::Boolean { value }) => {
                ParameterValue::Boolean { value: *value }
            }
            (ParameterType::Period, Input::Period { value }) => ParameterValue::Period {
                value: value.clone(),
            },
            (ParameterType::Entity, Input::Entity { value }) => {
                let entry = service.memory.resolve_entity(*value).map_err(|_| stale())?;
                if entry.revision.entity_id != *value {
                    return Err(stale());
                }
                entities.insert(*value, (entry.entity.name, entry.revision));
                ParameterValue::Entity { value: *value }
            }
            (
                kind @ (ParameterType::DocumentVersion | ParameterType::FileReference),
                Input::Document { value },
            ) => {
                let (reference, scope) = documents.method_reference(*value).map_err(|_| stale())?;
                files.push(json!({"parameter":binding.key,"document":value,"reference":reference}));
                if *kind == ParameterType::DocumentVersion {
                    ParameterValue::DocumentVersion {
                        value: reference.source_revision,
                    }
                } else {
                    file_scopes.push((reference.source.clone(), scope));
                    ParameterValue::FileReference { value: reference }
                }
            }
            _ => return Err(invalid()),
        };
        value.validate().map_err(|_| invalid())?;
        if binding.key == "project"
            && let ParameterValue::Entity { value: project } = &value
            && input.project != Some(*project)
        {
            return Err(invalid());
        }
        parameters.push(BoundParameter {
            key: binding.key.clone(),
            value,
        });
    }
    if let Some(project) = input.project
        && procedure
            .draft
            .parameters
            .iter()
            .any(|p| p.key == "project" && p.value_type == ParameterType::Entity)
        && !parameters.iter().any(|p| p.key == "project")
    {
        parameters.push(BoundParameter {
            key: "project".into(),
            value: ParameterValue::Entity { value: project },
        });
    }
    let now = authority.now;
    let epochs = authority.epochs;
    let foreground_generation = authority.foreground_generation;
    let expires_at = TimeMark {
        utc: now.utc + chrono::Duration::seconds(30),
        ..now.clone()
    };
    let context = ContextRequest {
        query: "Apply the selected method using explicitly supplied current facts.".into(),
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs.clone(),
            allowed_sources: method
                .references
                .iter()
                .map(|r| r.source.clone())
                .chain(parameters.iter().filter_map(|p| {
                    if let ParameterValue::FileReference { value } = &p.value {
                        Some(value.source.clone())
                    } else {
                        None
                    }
                }))
                .collect(),
            purpose: "prepare_current_work".into(),
        },
        period: None,
        token_budget: 24 * 1024,
    };
    let missing_required_file = procedure.draft.parameters.iter().any(|parameter| {
        parameter.required
            && matches!(
                parameter.value_type,
                ParameterType::FileReference | ParameterType::DocumentVersion
            )
            && !parameters.iter().any(|bound| bound.key == parameter.key)
    });
    let checked_at = now.clone();
    let request = ReuseRequest {
        expected_revision: procedure.revision.clone(),
        use_scope: UseScope::LongTerm,
        project: input.project,
        audience: input.audience.clone(),
        parameters,
        prerequisites: check_inputs(&input.prerequisites),
        exceptions: check_inputs(&input.exceptions),
        component_versions: input.component_versions.clone(),
        epochs: epochs.clone(),
        foreground_generation,
        at: now,
        expires_at,
    };
    let contributor = ProcedureContextContributor::for_repository_with_files(
        service.methods.clone(),
        file_scopes,
        move |_| {
            Ok(Some((
                request.clone(),
                ReuseAuthority {
                    now: crate::desktop_root::now(),
                    epochs: request.epochs.clone(),
                    foreground_generation,
                },
            )))
        },
    );
    let item = contributor
        .contribute(&context)
        .map_err(|_| invalid())?
        .pop()
        .ok_or_else(stale)?;
    let knowledge: Value = serde_json::from_str(&item.text).map_err(|_| stale())?;
    let labels: Vec<_> = entities
        .iter()
        .map(|(id, (name, _))| json!({"entity": id, "name": name}))
        .collect();
    Ok(AppliedMethod {
        option,
        revision: item.revision,
        title: procedure.draft.title,
        ready: item.uncertainty.is_none(),
        epochs: epochs.clone(),
        context: json!({"knowledge":knowledge,"entities":labels,"documents":files}),
        evidence: method.references,
        entities: entities
            .into_values()
            .map(|(_, revision)| revision)
            .collect(),
        missing_file_checked_at: (missing_required_file && item.uncertainty.is_some())
            .then_some(checked_at),
        project: input.project,
    })
}
