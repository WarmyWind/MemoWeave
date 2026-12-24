//! Root selects a currently bound method. Free query text never selects a
//! historical version or supplies policy, condition checks or permissions.
use crate::*;
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::EvidenceResolver;
use std::{collections::BTreeMap, sync::Arc};
#[derive(Clone)]
pub struct MethodContextBinding {
    pub procedure: Procedure,
    pub request: ReuseRequest,
    pub authority: ReuseAuthority,
}
pub type MethodContextBinder = Arc<
    dyn Fn(&ContextRequest) -> Result<Option<MethodContextBinding>, ProcedureError> + Send + Sync,
>;
type RepositoryBinding = (MethodContextBinding, Vec<SourceRef>);
type BindingResolver =
    Arc<dyn Fn(&ContextRequest) -> Result<Option<RepositoryBinding>, ProcedureError> + Send + Sync>;
pub struct ProcedureContextContributor {
    resolver: Arc<dyn EvidenceResolver>,
    bind: BindingResolver,
    file_scopes: Vec<(SourceRef, memoweave_policy::UseScope)>,
}
impl ProcedureContextContributor {
    pub fn new(resolver: Arc<dyn EvidenceResolver>, bind: MethodContextBinder) -> Self {
        Self {
            resolver,
            bind: Arc::new(move |request| bind(request).map(|b| b.map(|value| (value, vec![])))),
            file_scopes: vec![],
        }
    }

    /// Load the current confirmed definition from PRC on every binding check.
    /// The caller supplies current values and authority from its own turn.
    pub fn for_repository(
        methods: Arc<MethodRepository>,
        binding: impl Fn(
            &ContextRequest,
        ) -> Result<Option<(ReuseRequest, ReuseAuthority)>, ProcedureError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self::for_repository_with_files(methods, vec![], binding)
    }

    /// The context owner binds each already-authorized current file's scope.
    /// The method definition and its historical sources keep their own scope.
    pub fn for_repository_with_files(
        methods: Arc<MethodRepository>,
        file_scopes: Vec<(SourceRef, memoweave_policy::UseScope)>,
        binding: impl Fn(
            &ContextRequest,
        ) -> Result<Option<(ReuseRequest, ReuseAuthority)>, ProcedureError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        let resolver = methods.resolver.clone();
        Self {
            resolver,
            file_scopes,
            bind: Arc::new(move |context| {
                let Some((request, authority)) = binding(context)? else {
                    return Ok(None);
                };
                if request.epochs != context.scope.epochs || request.epochs != authority.epochs {
                    return Err(ProcedureError::Stale);
                }
                let method = methods.confirmed(
                    request.expected_revision.entity_id,
                    &request.use_scope,
                    &authority.epochs,
                )?;
                if method.procedure.revision != request.expected_revision {
                    return Err(ProcedureError::Stale);
                }
                Ok(Some((
                    MethodContextBinding {
                        procedure: method.procedure,
                        request,
                        authority,
                    },
                    method.references.into_iter().map(|r| r.source).collect(),
                )))
            }),
        }
    }
}
impl ContextContributor for ProcedureContextContributor {
    fn module_id(&self) -> &'static str {
        "PRC"
    }
    fn contribute(&self, request: &ContextRequest) -> Result<Vec<ContextItem>, DomainError> {
        let error = |code, key: &str| DomainError {
            code,
            message_key: key.into(),
            retryable: true,
            trace_id: RunId::new(),
            field: None,
        };
        if request.token_budget == 0 || request.scope.epochs.validate().is_err() {
            return Err(error(ErrorCode::InvalidInput, "procedure.context.request"));
        }
        let Some((binding, provenance)) = (self.bind)(request)
            .map_err(|_| error(ErrorCode::NotAuthorized, "procedure.context.binding"))?
        else {
            return Ok(vec![]);
        };
        if binding.authority.epochs != request.scope.epochs {
            return Err(error(ErrorCode::StaleEpoch, "procedure.context.epochs"));
        }
        let applicability = crate::parameters::assess_with_file_scopes(
            &binding.procedure,
            &binding.request,
            &binding.authority,
            &*self.resolver,
            &self.file_scopes,
        )
        .map_err(|_| error(ErrorCode::StaleEpoch, "procedure.context.applicability"))?;
        let mut sources = provenance
            .iter()
            .map(|source| (source.idempotency_key(), source.clone()))
            .collect::<BTreeMap<_, _>>();
        for reference in binding
            .procedure
            .draft
            .references()
            .into_iter()
            .chain(binding.procedure.confirmation.iter().map(|c| &c.reference))
        {
            sources.insert(reference.source.idempotency_key(), reference.source.clone());
        }
        for value in &binding.request.parameters {
            if let ParameterValue::FileReference { value } = &value.value {
                sources.insert(value.source.idempotency_key(), value.source.clone());
            }
        }
        if sources
            .values()
            .any(|s| !request.scope.allowed_sources.contains(s))
        {
            return Err(error(
                ErrorCode::NotAuthorized,
                "procedure.context.source_scope",
            ));
        }
        let ready = matches!(applicability.state, ApplicabilityState::Applicable);
        let steps = if ready {
            binding.procedure.draft.steps.iter().map(|s|render_instruction(&s.instruction,&applicability.parameters).map(|instruction|serde_json::json!({"key":s.key,"instruction":instruction,"verification":s.verification}))).collect::<Result<Vec<_>,_>>().map_err(|_|error(ErrorCode::InvalidInput,"procedure.context.parameters"))?
        } else {
            vec![]
        };
        let text=serde_json::json!({"kind":"confirmed_method_knowledge","method":binding.procedure.revision,"scope":binding.procedure.draft.scope,"applicability":applicability,"steps":steps,"execution_authority":"requires_separate_policy_and_execution_scope"}).to_string();
        if text.len() > request.token_budget as usize {
            return Err(error(
                ErrorCode::InvalidInput,
                "procedure.context.whole_method_exceeds_budget",
            ));
        }
        let (current, current_provenance) = (self.bind)(request)
            .map_err(|_| error(ErrorCode::StaleEpoch, "procedure.context.recheck"))?
            .ok_or_else(|| error(ErrorCode::StaleEpoch, "procedure.context.withdrawn"))?;
        if serde_json::to_value(&current.procedure).ok()
            != serde_json::to_value(&binding.procedure).ok()
            || current.authority.epochs != binding.authority.epochs
            || current.authority.foreground_generation != binding.authority.foreground_generation
            || current_provenance != provenance
            || serde_json::to_value(&current.request).ok()
                != serde_json::to_value(&binding.request).ok()
        {
            return Err(error(ErrorCode::StaleEpoch, "procedure.context.changed"));
        }
        crate::parameters::assess_with_file_scopes(
            &current.procedure,
            &current.request,
            &current.authority,
            &*self.resolver,
            &self.file_scopes,
        )
        .map_err(|_| error(ErrorCode::StaleEpoch, "procedure.context.final_sources"))?;
        Ok(vec![ContextItem {
            revision: binding.procedure.revision,
            text,
            sources: sources.into_values().collect(),
            uncertainty: (!ready).then(|| "当前方法有未满足条件或需重验；不能继续默认步骤".into()),
        }])
    }
}
