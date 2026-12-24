//! Structured recall + reciprocal rank fusion. Rank is not evidence strength.
use crate::{semantic::*, *};
use memoweave_domain::calendar::occurrence_day;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{FactView, MemoryQuery, MemoryRepository};
use memoweave_model_gateway::ModelProvider;
use memoweave_tasks::{TaskRecord, TaskRepository};
use memoweave_understanding::outcomes::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridQuery {
    #[serde(default)]
    pub operation_use_scope: Option<memoweave_policy::UseScope>,
    #[serde(default)]
    pub input_use_scope: Option<memoweave_policy::UseScope>,
    pub lexical: FulltextQuery,
    pub valid_at: TimeMark,
    pub known_at: TimeMark,
    pub task_ids: Vec<EntityId>,
    pub object_ids: Vec<EntityId>,
    pub work_events: Vec<EntityId>,
    pub relation_hops: u8,
    pub query_source: Option<EvidenceRef>,
    #[serde(default)]
    pub ephemeral_query: bool,
}
pub type HybridGate = Arc<dyn Fn(&HybridQuery) -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactGroup {
    pub primary: Option<FactView>,
    pub conflicts: Vec<FactView>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankedEvidence {
    pub project: Option<EntityId>,
    pub reference: EvidenceRef,
    pub exact_text: String,
    pub canonical_group: String,
    pub reciprocal_rank: f64,
    pub retrievers: BTreeSet<String>,
    #[serde(default)]
    pub semantic_score: Option<f64>,
}
impl Drop for RankedEvidence {
    fn drop(&mut self) {
        self.exact_text.zeroize();
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridResult {
    pub query_id: RunId,
    pub query_revision: u32,
    pub mode: QueryMode,
    pub facts: Vec<FactGroup>,
    pub tasks: Vec<TaskRecord>,
    pub events: Vec<WorkEventRecord>,
    pub evidence: Vec<RankedEvidence>,
    pub gaps: Vec<ContextGap>,
    /// Canonical observations, never projections or duplicate recorders.
    pub independent_source_groups: u64,
}
pub struct HybridSearch {
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    tasks: Arc<TaskRepository>,
    outcomes: Arc<OutcomeStore>,
    lexical: Arc<FulltextIndex>,
    semantic: Option<Arc<SemanticIndex>>,
    gate: HybridGate,
}
fn gap(code: &str) -> ContextGap {
    ContextGap {
        code: code.into(),
        description: code.into(),
        relevant_sources: vec![],
        competing_objects: vec![],
    }
}
impl HybridSearch {
    fn selected_event(
        &self,
        id: EntityId,
        q: &HybridQuery,
    ) -> Result<WorkEventRecord, memoweave_understanding::UnderstandingError> {
        if let Some(at) = &q.lexical.query.known_at {
            self.outcomes.event_as_known(
                id,
                &q.lexical.query.use_scope,
                &q.lexical.processing_epochs,
                at,
            )
        } else {
            self.outcomes
                .event(id, &q.lexical.query.use_scope, &q.lexical.processing_epochs)
        }
    }
    pub fn task_current_token(
        &self,
        id: EntityId,
        scope: &memoweave_policy::UseScope,
    ) -> Result<RevisionRef, RetrievalError> {
        self.tasks
            .current_revision_token(id, scope)
            .map_err(|_| RetrievalError::Unavailable)
    }
    pub fn current_task(
        &self,
        id: EntityId,
        scope: &memoweave_policy::UseScope,
    ) -> Result<TaskRecord, RetrievalError> {
        self.tasks
            .task(id, scope)
            .map_err(|_| RetrievalError::Unavailable)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        tasks: Arc<TaskRepository>,
        outcomes: Arc<OutcomeStore>,
        lexical: Arc<FulltextIndex>,
        semantic: Option<Arc<SemanticIndex>>,
        gate: HybridGate,
    ) -> Self {
        Self {
            sources,
            memory,
            tasks,
            outcomes,
            lexical,
            semantic,
            gate,
        }
    }
    fn project_matches(&self, q: &HybridQuery, p: Option<EntityId>) -> bool {
        match q.lexical.query.project_hint {
            None => true,
            Some(h) => self
                .memory
                .resolve_entity(h)
                .ok()
                .zip(p.and_then(|p| self.memory.resolve_entity(p).ok()))
                .is_some_and(|(a, b)| a.entity.id == b.entity.id),
        }
    }
    fn live(&self, q: &HybridQuery) -> bool {
        (self.gate)(q) && q.lexical.processing_epochs.validate().is_ok()
    }
    pub fn search(
        &self,
        q: &HybridQuery,
        provider: Option<&dyn ModelProvider>,
    ) -> Result<HybridResult, RetrievalError> {
        q.lexical.query.validate()?;
        q.valid_at.validate().map_err(|_| RetrievalError::Invalid)?;
        q.known_at.validate().map_err(|_| RetrievalError::Invalid)?;
        if q.lexical.query.mode() == QueryMode::PeriodEnumeration
            || q.relation_hops > 2
            || q.task_ids.len() > 50
            || q.object_ids.len() > 50
            || q.work_events.len() > 50
            || !self.live(q)
            || q.lexical
                .query
                .known_at
                .as_ref()
                .is_some_and(|t| *t != q.known_at)
        {
            return Err(RetrievalError::Invalid);
        }
        let scope = &q.lexical.query.use_scope;
        let historical = q.lexical.query.mode() == QueryMode::HistoryExplanation;
        let needle = q.lexical.query.text.to_lowercase();
        let task_phrases = tokenizer::han_task_title_phrases(&needle);
        let mut result = HybridResult {
            query_id: q.lexical.query.query_id,
            query_revision: q.lexical.query.revision,
            mode: q.lexical.query.mode(),
            facts: vec![],
            tasks: vec![],
            events: vec![],
            evidence: vec![],
            gaps: vec![],
            independent_source_groups: 0,
        };
        let task_snapshot = self
            .tasks
            .snapshot_revisions(scope, Some(&q.known_at))
            .map_err(|_| RetrievalError::Unavailable)?;
        if !task_snapshot.unknown_knowledge_time.is_empty() {
            result.gaps.push(gap("legacy_task_knowledge_time_unknown"));
        }
        const TASK_LIMIT: usize = 50;
        let mut phrase_matches = Vec::new();
        let mut task_budget_exceeded = false;
        for revision in task_snapshot.revisions {
            match self
                .tasks
                .read_snapshot_revision(&revision, scope, historical)
            {
                Ok(task) if self.project_matches(q, task.task.project) => {
                    if q.task_ids.contains(&task.task.task_id)
                        || q.lexical.query.project_hint.is_some()
                        || tokenizer::task_title_matches(&task.task.title, &needle)
                        || tokenizer::structured_content_matches(&task.task.title, &needle)
                        || task
                            .task
                            .requirements
                            .iter()
                            .any(|req| tokenizer::structured_content_matches(req, &needle))
                    {
                        if result.tasks.len() == TASK_LIMIT {
                            task_budget_exceeded = true;
                            break;
                        }
                        result.tasks.push(task);
                    } else if phrase_matches.len() <= TASK_LIMIT
                        && task_phrases.iter().any(|term| task.task.title.contains(term))
                    {
                        phrase_matches.push(task);
                    }
                }
                Err(_) => result.gaps.push(gap("task_snapshot_currently_unavailable")),
                _ => {}
            }
        }
        let remaining = TASK_LIMIT - result.tasks.len();
        if task_budget_exceeded || phrase_matches.len() > remaining {
            result
                .gaps
                .push(gap("structured_task_budget_requires_narrowing"));
        }
        result.tasks.extend(phrase_matches.into_iter().take(remaining));
        let mq = MemoryQuery {
            project: None,
            subject: None,
            predicate: None,
            valid_at: q.valid_at.clone(),
            known_at: q.known_at.clone(),
            include_unknown: true,
            use_scope: scope.clone(),
            limit: 1000,
        };
        for group in self
            .memory
            .snapshot_claims(&mq)
            .map_err(|_| RetrievalError::Unavailable)?
        {
            let primary = match self.memory.read_selected_fact(
                &group.primary,
                &group.head_revision,
                scope,
                historical,
            ) {
                Ok(f) => Some(f),
                Err(memoweave_memory::MemoryError::Conflict) => return Err(RetrievalError::Stale),
                Err(_) => None,
            };
            let mut conflicts = vec![];
            for r in group.conflicts {
                match self.memory.read_fact(&r, scope, historical) {
                    Ok(f) => conflicts.push(f),
                    Err(_) => result
                        .gaps
                        .push(gap("conflict_counterpart_currently_unavailable")),
                }
            }
            if primary.is_none() {
                result.gaps.push(gap("primary_fact_currently_unavailable"));
            }
            let relevant = primary.iter().chain(conflicts.iter()).any(|f| {
                self.project_matches(q, f.claim.body.project)
                    && (q
                        .object_ids
                        .iter()
                        .any(|id| Some(*id) == f.claim.body.subject)
                        || q.lexical.query.project_hint.is_some()
                        || tokenizer::structured_content_matches(&f.claim.body.predicate, &needle)
                        || f.claim.body.fields.values().any(|v| {
                            tokenizer::structured_content_matches(&v.to_string(), &needle)
                        }))
            });
            if relevant {
                if result.facts.len() >= 50 {
                    result
                        .gaps
                        .push(gap("structured_fact_budget_requires_narrowing"));
                    break;
                }
                result.facts.push(FactGroup { primary, conflicts });
            }
        }
        let mut frontier = q.work_events.clone();
        if !q.lexical.query.event_refs.is_empty() {
            result
                .gaps
                .push(gap("event_reference_requires_core_binding"));
        }
        if !q.object_ids.is_empty() {
            let snapshot = self
                .outcomes
                .snapshot_event_ids(scope, None, &q.known_at)
                .map_err(|_| RetrievalError::Unavailable)?;
            for pointer in snapshot
                .matched
                .into_iter()
                .chain(snapshot.unknown_occurrence)
            {
                if !self.project_matches(q, pointer.project) {
                    continue;
                }
                if let Ok(e) = self.selected_event(pointer.id, q)
                    && e.command
                        .object
                        .as_ref()
                        .is_some_and(|o| q.object_ids.contains(&o.entity_id))
                {
                    frontier.push(e.id);
                }
            }
        }
        let mut seen = BTreeSet::new();
        for depth in 0..=q.relation_hops {
            let mut next = vec![];
            for id in frontier {
                if !seen.insert(id) {
                    continue;
                }
                match self.selected_event(id, q) {
                    Ok(e)
                        if self.project_matches(q, e.event.project)
                            && e.known_at.utc <= q.known_at.utc =>
                    {
                        if result.events.len() >= 150 {
                            result
                                .gaps
                                .push(gap("relation_expansion_budget_requires_narrowing"));
                            break;
                        }
                        if depth < q.relation_hops {
                            next.extend(
                                self.outcomes
                                    .event_neighbor_ids(
                                        e.id,
                                        scope,
                                        &q.known_at,
                                        &q.lexical.processing_epochs,
                                    )
                                    .map_err(|_| RetrievalError::Stale)?,
                            );
                        }
                        result.events.push(e);
                    }
                    _ => result
                        .gaps
                        .push(gap("relation_endpoint_currently_unavailable")),
                }
            }
            frontier = next;
        }
        let strict_history = q.lexical.query.known_at.is_some();
        let lexical = if strict_history {
            FulltextResult {
                query_id: q.lexical.query.query_id,
                query_revision: q.lexical.query.revision,
                hits: vec![],
                gaps: vec!["historical_unversioned_text_omitted".into()],
                use_scope: scope.clone(),
                processing_epochs: q.lexical.processing_epochs.clone(),
            }
        } else {
            self.lexical.search(&q.lexical)?
        };
        let mut lists = vec![(
            "fulltext",
            lexical
                .hits
                .iter()
                .map(|h| (h.reference.clone(), h.exact_text.clone(), h.project, None))
                .collect::<Vec<_>>(),
        )];
        for code in lexical.gaps {
            result.gaps.push(gap(&code));
        }
        if !strict_history
            && let (Some(index), Some(provider), Some(source)) =
                (&self.semantic, provider, &q.query_source)
        {
            let semantic = index.search(
                &SemanticQuery {
                    operation_use_scope: q.operation_use_scope.clone(),
                    input_use_scope: q.input_use_scope.clone(),
                    query: q.lexical.query.clone(),
                    query_source: source.clone(),
                    processing_epochs: q.lexical.processing_epochs.clone(),
                    limit: q.lexical.limit.min(100),
                    ephemeral_query: q.ephemeral_query,
                },
                provider,
            )?;
            lists.push((
                "semantic",
                semantic
                    .hits
                    .iter()
                    .map(|h| {
                        (
                            h.reference.clone(),
                            h.exact_text.clone(),
                            h.project,
                            Some(h.score),
                        )
                    })
                    .collect(),
            ));
            for code in semantic.gaps {
                result.gaps.push(gap(&code));
            }
        } else {
            result
                .gaps
                .push(gap("semantic_search_not_requested_or_unavailable"));
        }
        if !strict_history && *scope == memoweave_policy::UseScope::LongTerm {
            let question_day = occurrence_day(&OccurrenceTime::Known { at: q.valid_at.clone() });
            let time = crate::temporal::TemporalQuery::new(&q.lexical.query.text, question_day);
            let mut sources = Vec::new();
            for window in time.lookup_windows() {
                match self.sources.occurrence_candidates(window, 128) {
                    Ok((candidates, partial)) => {
                        for source in candidates { if !sources.contains(&source) { sources.push(source); } }
                        if partial { result.gaps.push(gap("occurrence_candidate_budget_reached")); }
                    }
                    Err(_) => result.gaps.push(gap("occurrence_lookup_unavailable")),
                }
            }
            if !sources.is_empty() {
                let mut timed = q.lexical.clone();
                timed.limit = timed.limit.min(16);
                let hits = self.lexical.search_in_occurrence_sources(&timed, &sources)?;
                result.gaps.extend(hits.gaps.iter().map(|code| gap(code)));
                lists.push(("occurrence_text", hits.hits.iter()
                    .map(|hit| (hit.reference.clone(), hit.exact_text.clone(), hit.project, None)).collect()));
            }
        }
        let mut resolved_cache: std::collections::HashMap<EvidenceRef, ResolvedEvidence> =
            std::collections::HashMap::new();
        let mut fused: BTreeMap<(String, String), RankedEvidence> = BTreeMap::new();
        for (retriever, list) in lists {
            let mut in_list = BTreeSet::new();
            for (rank, (reference, text, project, sem_score)) in list.into_iter().enumerate() {
                let resolved = if let Some(cached) = resolved_cache.get(&reference) {
                    cached.clone()
                } else {
                    let fresh = self
                        .sources
                        .resolve(&reference, scope)
                        .map_err(|_| RetrievalError::Stale)?;
                    resolved_cache.insert(reference.clone(), fresh.clone());
                    fresh
                };
                if resolved.current_revision != reference.source_revision
                    || resolved.exact_text.as_deref() != Some(&text)
                {
                    return Err(RetrievalError::Stale);
                }
                let key = (resolved.canonical_group.clone(), text.clone());
                if !in_list.insert(key.clone()) {
                    continue;
                }
                let entry = fused.entry(key).or_insert(RankedEvidence {
                    project,
                    reference,
                    exact_text: text,
                    canonical_group: resolved.canonical_group,
                    reciprocal_rank: 0.,
                    retrievers: BTreeSet::new(),
                    semantic_score: None,
                });
                entry.reciprocal_rank += 1. / (60. + rank as f64 + 1.);
                entry.retrievers.insert(retriever.into());
                if let Some(score) = sem_score {
                    entry.semantic_score = Some(entry.semantic_score.map_or(score, |old| old.max(score)));
                }
            }
        }
        result.evidence = fused.into_values().collect();
        result.evidence.sort_by(|a, b| {
            b.reciprocal_rank
                .total_cmp(&a.reciprocal_rank)
                .then_with(|| {
                    a.reference
                        .source
                        .idempotency_key()
                        .cmp(&b.reference.source.idempotency_key())
                })
        });
        result.evidence.truncate(q.lexical.limit as usize);
        let mut groups = BTreeSet::new();
        for reference in self.references(&result) {
            if let Some(source) = resolved_cache.get(reference) {
                groups.insert(source.canonical_group.clone());
            } else if let Ok(source) = self.sources.resolve(reference, scope) {
                groups.insert(source.canonical_group.clone());
                resolved_cache.insert(reference.clone(), source);
            }
        }
        result.independent_source_groups = groups.len() as u64;
        self.check_result(q, &result)?;
        Ok(result)
    }
    fn references<'a>(&self, r: &'a HybridResult) -> Vec<&'a EvidenceRef> {
        let mut references = Vec::new();
        for reference in r
            .evidence
            .iter()
            .map(|e| &e.reference)
            .chain(
                r.facts
                    .iter()
                    .flat_map(|g| g.primary.iter().chain(&g.conflicts))
                    .flat_map(|f| &f.claim.body.evidence),
            )
            .chain(
                r.tasks
                    .iter()
                    .flat_map(|t| t.task.sources.iter().chain(&t.context_evidence)),
            )
            .chain(
                r.events
                    .iter()
                    .flat_map(|e| e.event.evidence.iter().map(|p| &p.reference)),
            )
        {
            if !references.contains(&reference) {
                references.push(reference);
            }
        }
        references
    }
    pub fn check_result(&self, q: &HybridQuery, r: &HybridResult) -> Result<(), RetrievalError> {
        let historical = q.lexical.query.mode() == QueryMode::HistoryExplanation;
        let scope = &q.lexical.query.use_scope;
        if !self.live(q)
            || r.evidence
                .iter()
                .any(|e| !self.project_matches(q, e.project))
            || r.facts
                .iter()
                .flat_map(|g| g.primary.iter().chain(&g.conflicts))
                .any(|f| !self.project_matches(q, f.claim.body.project))
            || r.tasks
                .iter()
                .any(|t| !self.project_matches(q, t.task.project))
            || r.events
                .iter()
                .any(|e| !self.project_matches(q, e.event.project))
            || r.query_id != q.lexical.query.query_id
            || r.query_revision != q.lexical.query.revision
            || r.facts
                .iter()
                .flat_map(|g| g.primary.iter().chain(&g.conflicts))
                .any(|f| {
                    !self
                        .memory
                        .read_fact(&f.claim.revision, scope, historical)
                        .is_ok_and(|fresh| fresh.claim.known_until == f.claim.known_until)
                })
            || r.tasks.iter().any(|t| {
                self.tasks
                    .read_snapshot_revision(&t.task.revision, scope, historical)
                    .is_err()
            })
            || r.events.iter().any(|e| {
                !self
                    .selected_event(e.id, q)
                    .is_ok_and(|current| current.current_token() == e.current_token())
            })
        {
            return Err(RetrievalError::Stale);
        }
        for reference in self.references(r) {
            // A literal hit can also be cited by a fact, task or event. Use the
            // same fresh resolution for all occurrences in this validation.
            let source = self
                .sources
                .resolve(reference, scope)
                .map_err(|_| RetrievalError::Stale)?;
            if r.evidence
                .iter()
                .filter(|hit| &hit.reference == reference)
                .any(|hit| {
                    source.current_revision != reference.source_revision
                        || source.exact_text.as_deref() != Some(hit.exact_text.as_str())
                })
            {
                return Err(RetrievalError::Stale);
            }
        }
        Ok(())
    }
    pub fn serialized_search(
        &self,
        q: &HybridQuery,
        provider: Option<&dyn ModelProvider>,
    ) -> Result<Zeroizing<Vec<u8>>, RetrievalError> {
        let result = self.search(q, provider)?;
        let bytes =
            Zeroizing::new(serde_json::to_vec(&result).map_err(|_| RetrievalError::Invalid)?);
        self.check_result(q, &result)?;
        Ok(bytes)
    }
}
