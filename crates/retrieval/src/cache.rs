//! Volatile packages and provenance; cache IDs are not serializable capabilities.
use crate::{context_builder::*, hybrid::*, *};
use memoweave_domain::*;
use memoweave_ingestion::EvidenceRef;
use memoweave_policy::UseScope;
use memoweave_understanding::context::ContextRead;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zeroize::Zeroize;
#[derive(Debug, Clone)]
pub struct ContextHandle {
    pub(crate) package: RunId,
    pub(crate) owner: RunId,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ContextInput {
    pub reference: EvidenceRef,
    pub stored_scope: UseScope,
}
#[derive(Clone)]
pub(crate) struct CacheEntry {
    pub request: BuildRequest,
    pub package: ContextPackage,
    pub inputs: Vec<ContextInput>,
    pub clarification_inputs: Vec<ContextInput>,
    pub hybrid_query: HybridQuery,
    pub hybrid: HybridResult,
    pub state: ContextState,
    pub context_read: Option<ContextRead>,
    pub context_revision: Option<RevisionRef>,
    pub metered: memoweave_model_gateway::TokenCount,
    pub request_hash: String,
    pub rule_heads: Vec<(RevisionRef, RevisionRef, UseScope)>,
    pub task_heads: Vec<(EntityId, UseScope, RevisionRef)>,
}
impl Drop for CacheEntry {
    fn drop(&mut self) {
        self.package.goal.zeroize();
        self.hybrid_query.lexical.query.text.zeroize();
        fn erase(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::String(s) => s.zeroize(),
                serde_json::Value::Array(a) => a.iter_mut().for_each(erase),
                serde_json::Value::Object(o) => o.values_mut().for_each(erase),
                _ => {}
            }
        }
        for group in &mut self.hybrid.facts {
            for f in group.primary.iter_mut().chain(&mut group.conflicts) {
                for v in f.claim.body.fields.values_mut() {
                    erase(v);
                }
            }
        }
        for fact in &mut self.package.facts {
            fact.text.zeroize();
        }
        for e in &mut self.package.evidence {
            if let Some(t) = &mut e.exact_text {
                t.zeroize();
            }
        }
        for e in &mut self.package.work_events {
            e.contribution_extent.zeroize();
        }
    }
}
#[derive(Default)]
pub(crate) struct ContextCache {
    pub entries: BTreeMap<RunId, CacheEntry>,
    pub questions: BTreeMap<RunId, BuildRequest>,
}
