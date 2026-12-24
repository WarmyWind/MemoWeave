//! Default application's real read graph. No foreground observation is invented.
use crate::{
    desktop_modules::ScopeRead, lifecycle_registry::LifecycleModules, profile::LocalProfile,
};
use memoweave_domain::*;
use memoweave_retrieval::{context_builder::*, hybrid::HybridSearch};
use std::sync::Arc;
pub(crate) fn hybrid(
    _profile: &Arc<LocalProfile>,
    modules: &LifecycleModules,
    read: ScopeRead,
) -> Arc<HybridSearch> {
    Arc::new(HybridSearch::new(
        modules.sources.clone(),
        modules.memory.clone(),
        modules.tasks.clone(),
        modules.outcomes.clone(),
        modules.lexical.clone(),
        Some(modules.semantic.clone()),
        Arc::new(move |q| read(&q.lexical.query.use_scope, &q.lexical.processing_epochs)),
    ))
}
pub(crate) fn builder(
    profile: &Arc<LocalProfile>,
    modules: &LifecycleModules,
    read: ScopeRead,
) -> Arc<ContextBuilder> {
    let hybrid = hybrid(profile, modules, read.clone());
    let authority = profile.clone();
    Arc::new(ContextBuilder::new(
        modules.sources.clone(),
        modules.memory.clone(),
        hybrid,
        modules.context.clone(),
        Arc::new(move || ContextState {
            epochs: authority
                .policy()
                .cache_stamp()
                .map(|s| s.epochs)
                .unwrap_or(Epochs {
                    policy: 0,
                    deletion: 0,
                }),
            foreground_generation: 0,
            memory_seq: authority.storage().memory_seq().unwrap_or(0),
            now: TimeMark {
                utc: chrono::Utc::now(),
                original_timezone: "Asia/Shanghai".into(),
                uncertainty_ms: 0,
            },
        }),
        Arc::new(move |r| {
            read(&r.operation_scope, &r.query.lexical.processing_epochs)
                && read(
                    &r.query.lexical.query.use_scope,
                    &r.query.lexical.processing_epochs,
                )
        }),
    ))
}
