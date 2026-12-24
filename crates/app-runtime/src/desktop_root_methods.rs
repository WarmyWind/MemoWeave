//! Native method authoring, evidence-bound extraction, and separate user review.
use super::*;
use memoweave_procedures::*;
use serde_json::Value;

#[path = "desktop_root_method_extraction.rs"]
mod extraction;

const SCOPE: UseScope = UseScope::LongTerm;

fn unavailable() -> UiError {
    error(
        "method_library_unavailable",
        "方法状态或工作记忆权限已变化，请刷新后重试。",
    )
}
fn invalid() -> UiError {
    error(
        "method_definition_invalid",
        "请核对步骤、变量名称和版本，并填完整每个核对项。",
    )
}

fn kind_text(kind: &ParameterType) -> Result<String, UiError> {
    let value = serde_json::to_value(kind).map_err(|_| invalid())?;
    value.as_str().map(str::to_owned).ok_or_else(invalid)
}

fn definition(input: &BuiltinMethodDefinition) -> Result<ProcedureDraft, UiError> {
    let parameters = input
        .parameters
        .iter()
        .map(|parameter| {
            Ok(ParameterDefinition {
                key: parameter.key.clone(),
                label: parameter.label.clone(),
                value_type: serde_json::from_value(Value::String(parameter.value_type.clone()))
                    .map_err(|_| invalid())?,
                required: parameter.required,
            })
        })
        .collect::<Result<Vec<_>, UiError>>()?;
    let steps = input
        .steps
        .iter()
        .enumerate()
        .map(|(index, step)| MethodStep {
            key: format!("step_{}", index + 1),
            instruction: step.instruction.clone(),
            inputs: parameters
                .iter()
                .filter(|parameter| {
                    step.instruction
                        .contains(&format!("${{{}}}", parameter.key))
                })
                .map(|parameter| parameter.key.clone())
                .collect(),
            outputs: vec![],
            verification: step.verification.clone(),
            evidence: vec![],
        })
        .collect();
    Ok(ProcedureDraft {
        schema_version: 1,
        title: input.title.clone(),
        scope: MethodScope {
            project: input.project,
            audience: input.audience.clone(),
            purpose: input.purpose.clone(),
        },
        parameters,
        steps,
        prerequisites: input
            .prerequisites
            .iter()
            .enumerate()
            .map(|(index, text)| MethodCondition {
                key: format!("prerequisite_{}", index + 1),
                description: text.clone(),
                evidence: vec![],
            })
            .collect(),
        exceptions: input
            .exceptions
            .iter()
            .map(|exception| MethodException {
                condition: exception.condition.clone(),
                response: exception.response.clone(),
                reason: None,
                evidence: vec![],
            })
            .collect(),
        versions: input
            .versions
            .iter()
            .map(|version| VersionConstraint {
                component: version.component.clone(),
                version: version.version.clone(),
                evidence: vec![],
            })
            .collect(),
        unknowns: vec![],
        use_scope: SCOPE,
    })
}

fn view(
    record: MethodRecord,
    projects: &memoweave_retrieval::context_builder::ContextBuilder,
    provenance: Option<BuiltinMethodProvenance>,
) -> Result<BuiltinMethodEntry, UiError> {
    let procedure = record.procedure;
    let draft = procedure.draft;
    let state = match procedure.state {
        ProcedureState::Candidate => "candidate",
        ProcedureState::AwaitingReview => "awaiting_review",
        ProcedureState::Confirmed => "confirmed",
        ProcedureState::NeedsRevalidation => "needs_revalidation",
        ProcedureState::Disabled => "disabled",
    };
    Ok(BuiltinMethodEntry {
        revision: procedure.revision,
        state: state.into(),
        provenance,
        project_label: draft
            .scope
            .project
            .and_then(|project| projects.project_label(project).ok()),
        definition: BuiltinMethodDefinition {
            title: draft.title,
            purpose: draft.scope.purpose,
            project: draft.scope.project,
            audience: draft.scope.audience,
            parameters: draft
                .parameters
                .into_iter()
                .map(|parameter| {
                    Ok(BuiltinMethodParameter {
                        value_type: kind_text(&parameter.value_type)?,
                        key: parameter.key,
                        label: parameter.label,
                        required: parameter.required,
                    })
                })
                .collect::<Result<Vec<_>, UiError>>()?,
            steps: draft
                .steps
                .into_iter()
                .map(|step| BuiltinMethodStep {
                    instruction: step.instruction,
                    verification: step.verification,
                })
                .collect(),
            prerequisites: draft
                .prerequisites
                .into_iter()
                .map(|p| p.description)
                .collect(),
            exceptions: draft
                .exceptions
                .into_iter()
                .map(|e| BuiltinMethodException {
                    condition: e.condition,
                    response: e.response,
                })
                .collect(),
            versions: draft
                .versions
                .into_iter()
                .map(|v| BuiltinMethodVersion {
                    component: v.component,
                    version: v.version,
                })
                .collect(),
        },
    })
}

impl DesktopRoot {
    fn commit_preparation_example(&self, input: ExampleInput) -> Result<DesktopView, UiError> {
        let profile = self.profile.clone();
        let expected = input.epochs.clone();
        let live: crate::work_registry::WorkGate = Arc::new(move || {
            profile.memory_allowed(Stage::Persist)
                && profile
                    .policy()
                    .cache_stamp()
                    .is_ok_and(|stamp| stamp.epochs == expected)
        });
        let saved = self
            .works
            .execute(SCOPE, live, |work| {
                self.modules
                    .examples
                    .record_guarded(input, &|| work.is_live())
            })
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
        Ok(DesktopView::PreparationExampleRecorded { example: saved.id })
    }

    pub(super) fn record_preparation_exception(
        &self,
        session: RunId,
        turn: RunId,
    ) -> Result<DesktopView, UiError> {
        use crate::preparation_example::MISSING_FILE_TRACE;
        let _serial = self.method_edits.lock().map_err(|_| unavailable())?;
        let epochs = self.method_write_stamp()?;
        let key = format!("native-preparation:{turn}");
        if let Some(saved) = self
            .modules
            .examples
            .by_instance(&key, &SCOPE, &epochs)
            .map_err(|_| unavailable())?
        {
            if saved.kind == ExampleKind::ExecutedException {
                return Ok(DesktopView::PreparationExampleRecorded { example: saved.id });
            }
            return Err(unavailable());
        }
        let (block, dependencies) = self.pi.blocked_preparation(session, turn, &epochs)?;
        let (trace, epochs) = self.user_inputs.publish_linked(
            "已核对的准备例外",
            epochs.policy,
            vec![block.extension(dependencies)],
            |_| MISSING_FILE_TRACE.into(),
        )?;
        self.commit_preparation_example(ExampleInput {
            operation: JobId::new(),
            event_ids: vec![],
            evidence: vec![trace],
            parameters: block.parameters(),
            use_scope: SCOPE,
            epochs,
        })
    }

    pub(super) fn record_preparation_example(
        &self,
        event: EntityId,
    ) -> Result<DesktopView, UiError> {
        use crate::preparation_example::{PreparationExample, SAVED_COPY_TRACE};
        let _serial = self.method_edits.lock().map_err(|_| unavailable())?;
        let epochs = self.method_write_stamp()?;
        let evidence = PreparationExample::read(
            event,
            &epochs,
            &self.modules.outcomes,
            &self.modules.sources,
            &self.saved_proofs,
        )
        .map_err(|_| {
            error(
                "preparation_example_unavailable",
                "目前只能登记有原生保存及回读记录的长期准备实例。",
            )
        })?;
        if let Some(saved) = self
            .modules
            .examples
            .by_instance(&evidence.logical_instance(), &SCOPE, &epochs)
            .map_err(|_| unavailable())?
        {
            return Ok(DesktopView::PreparationExampleRecorded { example: saved.id });
        }
        let (trace, epochs) = self.user_inputs.publish_linked(
            "已核对的准备操作",
            epochs.policy,
            vec![evidence.extension()],
            |_| SAVED_COPY_TRACE.into(),
        )?;
        self.commit_preparation_example(ExampleInput {
            operation: JobId::new(),
            event_ids: vec![event],
            evidence: vec![trace],
            parameters: evidence.parameters(),
            use_scope: SCOPE,
            epochs,
        })
    }

    pub(super) fn builtin_methods(&self, after: Option<EntityId>) -> Result<DesktopView, UiError> {
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let memory_enabled = self.profile.memory_allowed(Stage::QueryDisplay)
            && self.profile.memory_allowed(Stage::Persist);
        let (methods, next) = if self.profile.memory_allowed(Stage::QueryDisplay) {
            let (entries, next) = self
                .modules
                .methods
                .library(after, &stamp.epochs)
                .map_err(|_| unavailable())?;
            (
                entries
                    .into_iter()
                    .map(|record| self.method_view(record, &stamp.epochs))
                    .collect::<Result<Vec<_>, _>>()?,
                next,
            )
        } else {
            (vec![], None)
        };
        if !self.profile.policy().cache_is_current(&stamp)
            || stamp.epochs.deletion != self.lifecycle.deletion_epoch()
        {
            return Err(unavailable());
        }
        Ok(DesktopView::BuiltinMethodLibrary {
            methods,
            next,
            memory_enabled,
            policy_revision: stamp.epochs.policy,
        })
    }

    fn method_write_stamp(&self) -> Result<Epochs, UiError> {
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        if stamp.epochs.deletion != self.lifecycle.deletion_epoch()
            || !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(unavailable());
        }
        Ok(stamp.epochs)
    }

    pub(super) fn save_builtin_method(
        &self,
        operation: JobId,
        expected: Option<RevisionRef>,
        expected_policy: u64,
        input: &BuiltinMethodDefinition,
    ) -> Result<DesktopView, UiError> {
        let draft = definition(input)?;
        let _serial = self.method_edits.lock().map_err(|_| unavailable())?;
        let current_epochs = self.method_write_stamp()?;
        let method = match &expected {
            Some(revision) => revision.entity_id,
            None => EntityId::try_from(operation.as_uuid()).map_err(|_| invalid())?,
        };
        if let Ok(prior) = self.modules.methods.get(method, &SCOPE, &current_epochs)
            && prior.operation == operation
        {
            let saved = self.method_view(prior, &current_epochs)?;
            if serde_json::to_value(&saved.definition).map_err(|_| invalid())?
                != serde_json::to_value(input).map_err(|_| invalid())?
            {
                return Err(unavailable());
            }
            return Ok(DesktopView::BuiltinMethodChanged {
                method: Box::new(saved),
                policy_revision: current_epochs.policy,
            });
        }
        if current_epochs.policy != expected_policy {
            return Err(unavailable());
        }
        if let Some(project) = input.project {
            self.context_builder
                .project_label(project)
                .map_err(|_| invalid())?;
        }
        if let Some(revision) = &expected {
            let current = self
                .modules
                .methods
                .get(method, &SCOPE, &current_epochs)
                .map_err(|_| unavailable())?;
            if current.procedure.revision != *revision
                || current.procedure.state == ProcedureState::Disabled
            {
                return Err(unavailable());
            }
        }
        let explanation = MethodExplanation {
            operation,
            method,
            expected,
            definition: draft,
        };
        let body = MethodRepository::explanation_text(&explanation).map_err(|_| invalid())?;
        if body.len() > 16384 {
            return Err(error(
                "method_definition_too_large",
                "这份方法说明超过了单次保存的长度。",
            ));
        }
        let (proof, epochs) =
            self.user_inputs
                .publish("用户讲解工作方法", expected_policy, |_| body)?;
        let record = self
            .modules
            .methods
            .explain(explanation, proof, &epochs)
            .map_err(|_| unavailable())?;
        self.pi.invalidate();
        Ok(DesktopView::BuiltinMethodChanged {
            method: Box::new(self.method_view(record, &epochs)?),
            policy_revision: epochs.policy,
        })
    }

    pub(super) fn review_builtin_method(
        &self,
        expected: &RevisionRef,
        expected_policy: u64,
        review: BuiltinMethodReview,
    ) -> Result<DesktopView, UiError> {
        let _serial = self.method_edits.lock().map_err(|_| unavailable())?;
        let epochs = self.method_write_stamp()?;
        if epochs.policy != expected_policy {
            return Err(unavailable());
        }
        let record = self
            .modules
            .methods
            .get(expected.entity_id, &SCOPE, &epochs)
            .map_err(|_| unavailable())?;
        let current = &record.procedure;
        if current.revision != *expected || current.state == ProcedureState::Disabled {
            return Err(unavailable());
        }
        let prior = current
            .draft
            .references()
            .first()
            .map(|r| (*r).clone())
            .ok_or_else(unavailable)?;
        let mut change = MethodChange {
            operation: JobId::new(),
            expected: expected.clone(),
            use_scope: SCOPE,
            epochs,
            action: MethodChangeAction::Disable { proof: prior },
        };
        let (label, body) = match review {
            BuiltinMethodReview::Confirm if current.state != ProcedureState::Confirmed => {
                ("用户确认工作方法", current.confirmation_text())
            }
            BuiltinMethodReview::Disable => (
                "用户停用工作方法",
                MethodRepository::change_confirmation_text(&change).map_err(|_| invalid())?,
            ),
            _ => return Err(unavailable()),
        };
        let (proof, epochs) = self.user_inputs.publish(label, expected_policy, |_| body)?;
        change.epochs = epochs.clone();
        change.action = match review {
            BuiltinMethodReview::Confirm => MethodChangeAction::Confirm { proof },
            BuiltinMethodReview::Disable => MethodChangeAction::Disable { proof },
        };
        let saved = self
            .modules
            .methods
            .change(change)
            .map_err(|_| unavailable())?;
        self.pi.invalidate();
        let record = self
            .modules
            .methods
            .get(saved.revision.entity_id, &SCOPE, &epochs)
            .map_err(|_| unavailable())?;
        Ok(DesktopView::BuiltinMethodChanged {
            method: Box::new(self.method_view(record, &epochs)?),
            policy_revision: epochs.policy,
        })
    }
}
