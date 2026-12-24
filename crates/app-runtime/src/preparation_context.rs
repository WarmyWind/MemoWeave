//! Root owns the connection between a pending user decision, ING proof, RET
//! package and EXE continuation. It never grants an output directory or route.
use crate::codex_dispatch::PreparationContextBinding;
use memoweave_domain::*;
use memoweave_execution::*;
use memoweave_ingestion::*;
use memoweave_model_gateway::{TextTokenCounter, egress::EgressError};
use memoweave_retrieval::{
    cache::{ContextHandle, ContextInput},
    context_builder::ContextBuilder,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use zeroize::Zeroize;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparationAnswer {
    pub schema_version: u32,
    pub binding: DecisionBinding,
    pub answer: String,
}
impl Drop for PreparationAnswer {
    fn drop(&mut self) {
        self.answer.zeroize();
    }
}
pub fn preparation_answer_text(
    binding: &DecisionBinding,
    answer: &str,
) -> Result<String, ExecutionError> {
    if answer.trim().is_empty() || answer.len() > 8192 || answer.contains('\0') {
        return Err(ExecutionError::Invalid);
    }
    serde_json::to_string(&PreparationAnswer {
        schema_version: 1,
        binding: binding.clone(),
        answer: answer.into(),
    })
    .map_err(|_| ExecutionError::Invalid)
}
#[derive(Clone)]
struct BoundContext {
    handle: ContextHandle,
    answers: Vec<SourceRef>,
}
pub struct RootPreparationContexts {
    builder: Arc<ContextBuilder>,
    sources: Arc<SourceStore>,
    counter: Arc<dyn TextTokenCounter>,
    contexts: Mutex<BTreeMap<RunId, BoundContext>>,
    edits: Mutex<()>,
}
impl RootPreparationContexts {
    pub fn new(
        builder: Arc<ContextBuilder>,
        sources: Arc<SourceStore>,
        counter: Arc<dyn TextTokenCounter>,
    ) -> Arc<Self> {
        Arc::new(Self {
            builder,
            sources,
            counter,
            contexts: Mutex::new(BTreeMap::new()),
            edits: Mutex::new(()),
        })
    }
    pub fn install(&self, run: RunId, handle: ContextHandle) -> Result<(), ExecutionError> {
        let package = self
            .builder
            .materialize(&handle)
            .map_err(|_| ExecutionError::Stale)?;
        if matches!(package.use_scope,memoweave_policy::UseScope::RunOnly{run_id} if run_id!=run) {
            return Err(ExecutionError::Invalid);
        }
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let mut contexts = self
            .contexts
            .lock()
            .map_err(|_| ExecutionError::Persistence)?;
        if contexts.len() >= 64 || contexts.contains_key(&run) {
            return Err(ExecutionError::Invalid);
        }
        contexts.insert(
            run,
            BoundContext {
                handle,
                answers: vec![],
            },
        );
        Ok(())
    }
    fn state(&self, run: RunId) -> Result<BoundContext, ExecutionError> {
        self.contexts
            .lock()
            .map_err(|_| ExecutionError::Persistence)?
            .get(&run)
            .cloned()
            .ok_or(ExecutionError::Unavailable)
    }
    pub fn current_context(
        &self,
        run: RunId,
    ) -> Result<memoweave_retrieval::ContextPackage, ExecutionError> {
        let state = self.state(run)?;
        self.builder
            .materialize(&state.handle)
            .map_err(|_| ExecutionError::Stale)
    }
    fn answer(
        &self,
        source: &SourceRef,
        scope: &memoweave_policy::UseScope,
    ) -> Result<PreparationAnswer, ExecutionError> {
        let record = self
            .sources
            .current(source, scope)
            .map_err(|_| ExecutionError::Stale)?;
        if record.kind != SourceKind::UserCorrection {
            return Err(ExecutionError::Invalid);
        }
        let view = self
            .sources
            .view(source, scope)
            .map_err(|_| ExecutionError::Stale)?;
        if view.units.len() != 1 || view.units[0].unit != DocumentUnit::UserStatement {
            return Err(ExecutionError::Invalid);
        }
        let text = &view.units[0].text;
        let statement: PreparationAnswer =
            serde_json::from_str(text).map_err(|_| ExecutionError::Invalid)?;
        if statement.schema_version != 1
            || preparation_answer_text(&statement.binding, &statement.answer)?.as_str() != text
        {
            return Err(ExecutionError::Invalid);
        }
        Ok(statement)
    }
    /// Additional RunGate predicate, combined by Root with its actual output
    /// lease/POL/route gate. During respond(), only one newly bound UI answer
    /// may precede its package update; the dispatcher cannot use it yet.
    pub fn allows_request(&self, request: &ExecutionRequest, answers: &[SourceRef]) -> bool {
        let Ok(state) = self.state(request.run) else {
            return false;
        };
        let Ok(package) = self.builder.materialize(&state.handle) else {
            return false;
        };
        if serde_json::to_value(&package).ok() != serde_json::to_value(&request.context).ok() {
            return false;
        }
        if answers == state.answers {
            return true;
        }
        if answers.len() != state.answers.len() + 1 || !answers.starts_with(&state.answers) {
            return false;
        }
        self.answer(answers.last().unwrap(), &request.scope.use_scope)
            .is_ok_and(|a| {
                a.binding.run == request.run
                    && a.binding.context_package == package.package_id
                    && a.binding.query_revision == package.query_revision
                    && a.binding.scope_revision == request.scope.revision
            })
    }
    pub fn permits_response(&self, response: &BackendResponse, request: &ExecutionRequest) -> bool {
        let BackendResponse::Clarification {
            binding,
            answer_source,
        } = response
        else {
            return false;
        };
        self.answer(answer_source, &request.scope.use_scope)
            .is_ok_and(|a| {
                serde_json::to_value(&a.binding).ok() == serde_json::to_value(binding).ok()
            })
    }
    pub fn binding(
        &self,
        request: &ExecutionRequest,
        answers: &[SourceRef],
    ) -> Result<PreparationContextBinding, EgressError> {
        let state = self.state(request.run).map_err(|_| EgressError::Revoked)?;
        if answers != state.answers || !self.allows_request(request, answers) {
            return Err(EgressError::Revoked);
        }
        Ok(PreparationContextBinding {
            builder: self.builder.clone(),
            handle: state.handle,
        })
    }
    /// The source was created by the Root's authorized user-input adapter. The
    /// accepted response is durable metadata only; the actual answer and all
    /// existing facts become a new volatile package before EXE can continue.
    pub fn accept_answer(
        &self,
        runtime: &ExecutionRuntime,
        binding: &DecisionBinding,
        reference: EvidenceRef,
    ) -> Result<RunInspection, ExecutionError> {
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let state = self.state(binding.run)?;
        let package = self
            .builder
            .materialize(&state.handle)
            .map_err(|_| ExecutionError::Stale)?;
        let statement = self.answer(&reference.source, &package.use_scope)?;
        let resolved = self
            .sources
            .resolve(&reference, &package.use_scope)
            .map_err(|_| ExecutionError::Stale)?;
        if resolved.current_revision != reference.source_revision
            || resolved.exact_text.as_deref()
                != Some(preparation_answer_text(binding, &statement.answer)?.as_str())
        {
            return Err(ExecutionError::Stale);
        }
        let repeated = state.answers.last() == Some(&reference.source);
        let handle = if repeated {
            state.handle
        } else {
            if binding.context_package != package.package_id
                || binding.query_revision != package.query_revision
            {
                return Err(ExecutionError::Stale);
            }
            runtime.respond(BackendResponse::Clarification {
                binding: binding.clone(),
                answer_source: reference.source.clone(),
            })?;
            let next = self
                .builder
                .supplement_clarification(
                    &state.handle,
                    &[ContextInput {
                        reference: reference.clone(),
                        stored_scope: package.use_scope.clone(),
                    }],
                    &*self.counter,
                )
                .map_err(|_| ExecutionError::Stale)?;
            let mut answers = state.answers;
            answers.push(reference.source);
            self.contexts
                .lock()
                .map_err(|_| ExecutionError::Persistence)?
                .insert(
                    binding.run,
                    BoundContext {
                        handle: next.clone(),
                        answers,
                    },
                );
            next
        };
        let context = self
            .builder
            .materialize(&handle)
            .map_err(|_| ExecutionError::Stale)?;
        runtime.refresh_clarified_context(binding, context)
    }
    pub fn end_run(&self, run: RunId) -> Result<(), ExecutionError> {
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        self.contexts
            .lock()
            .map_err(|_| ExecutionError::Persistence)?
            .remove(&run);
        self.builder.end_run(run).map_err(|_| ExecutionError::Stale)
    }
}
