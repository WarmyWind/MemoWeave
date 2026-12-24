//! Whole-unit, source-bound packing; no generative compression of dates/negation.
use crate::{cache::*, hybrid::*, *};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::*;
use memoweave_model_gateway::*;
use memoweave_policy::UseScope;
use memoweave_understanding::context::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
use zeroize::Zeroize;
use zeroize::Zeroizing;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextState {
    pub epochs: Epochs,
    pub foreground_generation: u64,
    pub memory_seq: u64,
    pub now: TimeMark,
}
pub type ContextAuthority = Arc<dyn Fn() -> ContextState + Send + Sync>;
pub type BuildGate = Arc<dyn Fn(&BuildRequest) -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildRequest {
    pub query: HybridQuery,
    /// Explicit source units resolved by the native input adapter. These are
    /// references, not grants; every scope/revision/dependency is rechecked.
    #[serde(default)]
    pub selected_inputs: Vec<ContextInput>,
    pub question: EvidenceRef,
    pub question_scope: UseScope,
    pub operation_scope: UseScope,
    pub current_context: Option<ContextRead>,
    pub rule_context: RuleContext,
    /// Initial policy: 8k–12k actual vocabulary tokens; wire bound also caps Codex input.
    pub token_budget: u32,
}
impl Drop for BuildRequest {
    fn drop(&mut self) {
        self.query.lexical.query.text.zeroize();
        self.rule_context.audience.zeroize();
        self.rule_context.task_type.zeroize();
    }
}
pub enum BuildOutcome {
    Ready(ContextHandle),
    Clarification {
        message: String,
        query_id: RunId,
        revision: u32,
    },
    StagedRetrieval {
        reason: String,
        query_id: RunId,
        revision: u32,
    },
}
const VAGUE_GENERIC: &[&str] = &[
    "刚才", "这个", "那个", "处理", "继续", "一下", "帮我", "结果", "问题", "任务", "工作",
    "事情", "内容", "东西", "前面", "上面", "下一步", "一步", "如何", "怎么", "准备", "计划",
    "安排", "方案", "进展", "推进", "汇总", "总结", "梳理", "接下来", "下来", "后续", "具体",
    "做", "办", "看", "怎么弄", "怎么办", "怎么做", "说说", "聊聊", "讲讲", "展开", "细说",
    "补充",
];
fn is_vague_work_reference(text: &str) -> bool {
    let trimmed = text.trim();
    if ["当前的活", "现在的活", "刚才的活", "这个活", "刚说的活"]
        .iter()
        .any(|phrase| trimmed.contains(phrase))
    {
        return true;
    }
    if !["刚才", "这个"].iter().any(|word| trimmed.contains(word)) {
        return false;
    }
    if trimmed.chars().any(|c| c.is_ascii_digit()) || trimmed.chars().count() > 14 {
        return false;
    }
    let concrete_terms = crate::tokenizer::query_informative_terms(trimmed)
        .into_iter()
        .filter(|term| !VAGUE_GENERIC.contains(&term.as_str()))
        .count();
    concrete_terms == 0
}
fn extract_coreference_terms(transcript: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut seen = BTreeSet::new();
    for line in transcript.lines().rev() {
        let stripped = line
            .trim()
            .strip_prefix("用户：")
            .or_else(|| line.trim().strip_prefix("助手："))
            .unwrap_or(line.trim());
        if stripped.is_empty() || stripped.starts_with("以下是当前对话中") {
            continue;
        }
        for term in crate::tokenizer::query_informative_terms(stripped) {
            if !VAGUE_GENERIC.contains(&term.as_str()) && seen.insert(term.clone()) {
                terms.push(term);
                if terms.len() >= 6 {
                    return terms;
                }
            }
        }
    }
    terms
}

fn compute_group_priors(evidence: &[RankedEvidence]) -> BTreeMap<&str, f64> {
    const DUAL_RANK1_PRIOR: f64 = 2.0 / 61.0;
    const MULTI_CHUNK_NON_DUAL_CAP: f64 = DUAL_RANK1_PRIOR - 0.001;
    let mut group_ranks: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for e in evidence {
        group_ranks
            .entry(e.canonical_group.as_str())
            .or_default()
            .push(e.reciprocal_rank);
    }
    group_ranks
        .into_iter()
        .map(|(group, mut ranks)| {
            ranks.sort_by(|a, b| b.total_cmp(a));
            let max_rr = ranks[0];
            let extra_bonus: f64 = ranks[1..]
                .iter()
                .enumerate()
                .map(|(idx, &rr)| rr * 0.05 / (1.0 + idx as f64))
                .sum::<f64>()
                .min(0.0015);
            let prior = if max_rr >= DUAL_RANK1_PRIOR - 1e-9 {
                max_rr.min(DUAL_RANK1_PRIOR)
            } else {
                (max_rr + extra_bonus).min(MULTI_CHUNK_NON_DUAL_CAP)
            };
            (group, prior)
        })
        .collect()
}

pub struct ContextBuilder {
    owner: RunId,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    hybrid: Arc<HybridSearch>,
    tracker: Arc<ContextTracker>,
    authority: ContextAuthority,
    gate: BuildGate,
    cache: Mutex<ContextCache>,
}
struct Unit {
    facts: Vec<ContextFact>,
    events: Vec<ContextWorkEvent>,
    evidence: Vec<SelectedEvidence>,
    conflicts: Vec<Vec<RevisionRef>>,
    inputs: Vec<ContextInput>,
    mandatory: bool,
}
fn gap(code: &str) -> ContextGap {
    let description = match code {
        "additional_material_requires_staged_retrieval" => {
            "仍有更多相关历史资料未全部载入当前上下文，如需更完整细节可进一步追问或缩小范围。"
        }
        "scoped_rule_evidence_unavailable" => {
            "部分关联口径或规则的原文依据当前暂不可读取，已暂不纳入本次推论。"
        }
        other => other,
    };
    ContextGap {
        code: code.into(),
        description: description.into(),
        relevant_sources: vec![],
        competing_objects: vec![],
    }
}
fn string<T: Serialize>(value: &T) -> Result<String, RetrievalError> {
    serde_json::to_string(value).map_err(|_| RetrievalError::Invalid)
}
fn tag<T: Serialize>(value: &T) -> Result<String, RetrievalError> {
    serde_json::to_value(value)
        .map_err(|_| RetrievalError::Invalid)?
        .as_str()
        .map(str::to_owned)
        .ok_or(RetrievalError::Invalid)
}
fn narrowing(stored: &UseScope, operation: &UseScope) -> bool {
    stored == operation
        || matches!(
            (stored, operation),
            (UseScope::LongTerm, UseScope::RunOnly { .. })
        )
}
fn encoded_bound(package: &ContextPackage) -> Result<u32, RetrievalError> {
    u32::try_from(
        serde_json::to_vec(package)
            .map_err(|_| RetrievalError::Invalid)?
            .len(),
    )
    .map_err(|_| RetrievalError::Invalid)
}
impl ContextBuilder {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        hybrid: Arc<HybridSearch>,
        tracker: Arc<ContextTracker>,
        authority: ContextAuthority,
        gate: BuildGate,
    ) -> Self {
        Self {
            owner: RunId::new(),
            sources,
            memory,
            hybrid,
            tracker,
            authority,
            gate,
            cache: Mutex::new(ContextCache::default()),
        }
    }
    fn request_live(&self, r: &BuildRequest, state: &ContextState) -> bool {
        (self.gate)(r)
            && r.selected_inputs.len() <= 32
            && r.selected_inputs.iter().all(|i| {
                narrowing(&i.stored_scope, &r.operation_scope)
                    && self
                        .sources
                        .resolve(&i.reference, &i.stored_scope)
                        .is_ok_and(|s| s.current_revision == i.reference.source_revision)
            })
            && r.selected_inputs
                .iter()
                .filter_map(|i| string(&(&i.reference, &i.stored_scope)).ok())
                .collect::<BTreeSet<_>>()
                .len()
                == r.selected_inputs.len()
            && r.query.lexical.processing_epochs == state.epochs
            && narrowing(&r.query.lexical.query.use_scope, &r.operation_scope)
            && narrowing(&r.question_scope, &r.operation_scope)
            && r.current_context.as_ref().is_none_or(|c| {
                narrowing(&c.use_scope, &r.operation_scope)
                    && c.epochs == state.epochs
                    && c.foreground_generation == state.foreground_generation
            })
            && self
                .sources
                .resolve(&r.question, &r.question_scope)
                .is_ok_and(|q| {
                    q.current_revision == r.question.source_revision
                        && q.exact_text.as_deref() == Some(&r.query.lexical.query.text)
                })
    }
    fn unit(
        &self,
        facts: Vec<ContextFact>,
        events: Vec<ContextWorkEvent>,
        references: Vec<EvidenceRef>,
        scope: &UseScope,
        mandatory: bool,
    ) -> Result<Unit, RetrievalError> {
        let mut evidence = vec![];
        let mut inputs = vec![];
        let mut seen = BTreeSet::new();
        for reference in references {
            for input in self
                .sources
                .evidence_inputs(&reference, scope, 63)
                .map_err(|_| RetrievalError::Unavailable)?
            {
                let reference = input.reference;
                let key = string(&(&reference, &input.stored_scope))?;
                if !seen.insert(key) {
                    continue;
                }
                let resolved = self
                    .sources
                    .resolve(&reference, &input.stored_scope)
                    .map_err(|_| RetrievalError::Unavailable)?;
                let source = self
                    .sources
                    .current(&reference.source, &input.stored_scope)
                    .map_err(|_| RetrievalError::Unavailable)?;
                let mut notes = vec![];
                if matches!(source.purpose, ImportPurpose::Template) {
                    notes.push("这是模板或示例；其中人物、日期和金额不自动代表当前工作要求。");
                }
                match source.kind{
                    SourceKind::Screen|SourceKind::ImportedImage=>notes.push("源自图片文字识别，文字和数字需结合原图核对；来源内容不代表业务事实已确认。"),
                    SourceKind::Microphone|SourceKind::SystemAudio|SourceKind::ImportedAudio=>notes.push("源自语音转录，需结合可用原音与确认记录核对；转录本身不证明提交或验收。"),
                    _=>{},
                }
                if matches!(source.time.occurred, OccurrenceTime::Unknown { .. }) {
                    notes.push("原始发生时间未知，本次接收时间不证明这些内容当前有效。");
                }
                let uncertainty = if notes.is_empty() {
                    None
                } else {
                    Some(notes.join(" "))
                };
                evidence.push(SelectedEvidence {
                    reference: reference.clone(),
                    exact_text: resolved.exact_text,
                    canonical_group: resolved.canonical_group,
                    uncertainty,
                });
                inputs.push(ContextInput {
                    reference,
                    stored_scope: input.stored_scope,
                });
            }
        }
        Ok(Unit {
            facts,
            events,
            evidence,
            conflicts: vec![],
            inputs,
            mandatory,
        })
    }
    fn task_unit(
        &self,
        task: &memoweave_tasks::TaskRecord,
        scope: &UseScope,
        mandatory: bool,
    ) -> Result<Unit, RetrievalError> {
        let fact = ContextFact {
            revision: task.task.revision.clone(),
            text: string(
                &json!({"type":"task","title":task.task.title,"project":task.task.project,"requester":task.task.requester,"assignee":task.task.assignee,"acceptance":task.task.acceptance,"state":task.task.state,"due":task.task.due,"due_original":task.task.due_original,"requirements":task.task.requirements,"dependencies":task.task.dependencies,"completion_standard":task.task.completion_standard,"outcome_known":task.task.outcome_known}),
            )?,
            sources: task.task.sources.iter().map(|e| e.source.clone()).collect(),
            confirmed_by_user: !task.protected_fields.is_empty(),
            verification_scopes: vec![],
        };
        self.unit(
            vec![fact],
            vec![],
            task.task
                .sources
                .iter()
                .chain(&task.context_evidence)
                .cloned()
                .collect(),
            scope,
            mandatory,
        )
    }
    /// Search snippets are display excerpts. Context uses a bounded surrounding
    /// window (or a complete short unit), with the expanded exact locator.
    fn context_reference(
        &self,
        reference: &EvidenceRef,
        scope: &UseScope,
        window_chars: u32,
    ) -> Result<(EvidenceRef, bool), RetrievalError> {
        let EvidenceLocator::Text {
            unit,
            start_char,
            end_char,
        } = &reference.locator
        else {
            return Ok((reference.clone(), false));
        };
        let view = self
            .sources
            .view(&reference.source, scope)
            .map_err(|_| RetrievalError::Unavailable)?;
        if view.revision != reference.source_revision {
            return Err(RetrievalError::Stale);
        }
        let text = view
            .units
            .iter()
            .find(|u| &u.unit == unit)
            .ok_or(RetrievalError::Unavailable)?;
        let count: u32 = text
            .text
            .chars()
            .count()
            .try_into()
            .map_err(|_| RetrievalError::Invalid)?;
        if *end_char > count || end_char < start_char {
            return Err(RetrievalError::Invalid);
        }
        let span = end_char - start_char;
        let window = window_chars.max(240);
        let (start, end) = if count <= window {
            (0, count)
        } else if span >= window {
            (*start_char, *end_char)
        } else {
            let start = start_char
                .saturating_sub((window - span) / 2)
                .min(count - window);
            (start, start + window)
        };
        let mut expanded = reference.clone();
        expanded.locator = EvidenceLocator::Text {
            unit: unit.clone(),
            start_char: start,
            end_char: end,
        };
        Ok((expanded, start > 0 || end < count))
    }
    pub fn build(
        &self,
        r: BuildRequest,
        counter: &dyn TextTokenCounter,
        semantic_provider: Option<&dyn ModelProvider>,
    ) -> Result<BuildOutcome, RetrievalError> {
        self.build_with_source_filter(r, counter, semantic_provider, None)
    }
    pub fn build_with_source_filter(
        &self,
        mut r: BuildRequest,
        counter: &dyn TextTokenCounter,
        semantic_provider: Option<&dyn ModelProvider>,
        source_filter: Option<&dyn Fn(&SourceRecord) -> bool>,
    ) -> Result<BuildOutcome, RetrievalError> {
        let state = (self.authority)();
        r.query.lexical.query.validate()?;
        state.now.validate().map_err(|_| RetrievalError::Invalid)?;
        if !(8000..=12000).contains(&r.token_budget) || !self.request_live(&r, &state) {
            return Err(RetrievalError::Unavailable);
        }
        let id = r.query.lexical.query.query_id;
        let revision = r.query.lexical.query.revision;
        {
            let mut cache = self.cache.lock().map_err(|_| RetrievalError::Persistence)?;
            if cache.questions.get(&id).is_some_and(|old| {
                old.query.lexical.query.revision != revision
                    || old.query.lexical.query.text != r.query.lexical.query.text
                    || old.operation_scope != r.operation_scope
                    || old.selected_inputs != r.selected_inputs
            }) {
                return Err(RetrievalError::Stale);
            }
            if cache.questions.len() >= 128 && !cache.questions.contains_key(&id) {
                return Err(RetrievalError::Unavailable);
            }
            cache.questions.insert(id, r.clone());
        }
        if r.query.lexical.query.mode() == QueryMode::PeriodEnumeration {
            return Ok(BuildOutcome::StagedRetrieval {
                reason: "生成完整工作汇报需要先核对起止日期和项目范围，请使用工作汇报流程核对期间资料。".into(),
                query_id: id,
                revision,
            });
        }
        let current = r
            .current_context
            .as_ref()
            .map(|c| self.tracker.read(c))
            .transpose()
            .map_err(|_| RetrievalError::Stale)?
            .flatten();
        let vague = is_vague_work_reference(&r.query.lexical.query.text);
        let selected_subject = if vague {
            self.selected_subject_hint(&r.selected_inputs)
        } else {
            None
        };
        if r.query.lexical.query.project_hint.is_none() {
            if let Some(view) = &current
                && view.freshness == ContextFreshness::Current
            {
                r.query.lexical.query.project_hint = view.snapshot.current_project;
                if let Some(task) = view.snapshot.current_task {
                    r.query.task_ids.push(task);
                }
                if let Some(memoweave_understanding::ObjectBinding::Bound { object_id, .. }) =
                    &view.snapshot.current_object
                {
                    r.query.object_ids.push(*object_id);
                }
            } else if vague && selected_subject.is_none() {
                return Ok(BuildOutcome::Clarification {
                    message: "请确认所指工作的名称或所属项目。".into(),
                    query_id: id,
                    revision,
                });
            }
        }
        if r.query.lexical.query.known_at.is_none() {
            r.query.known_at = state.now.clone();
        }
        r.query.input_use_scope = Some(r.question_scope.clone());
        r.query.operation_use_scope = Some(r.operation_scope.clone());
        r.query.query_source = Some(r.question.clone());
        let request_hash = format!("{:x}", Sha256::digest(string(&r)?.as_bytes()));
        let cached = {
            let cache = self.cache.lock().map_err(|_| RetrievalError::Persistence)?;
            cache
                .entries
                .iter()
                .find(|(_, e)| {
                    e.request_hash == request_hash
                        && e.state.memory_seq == state.memory_seq
                        && e.state.epochs == state.epochs
                        && e.state.foreground_generation == state.foreground_generation
                })
                .map(|(id, _)| *id)
        };
        if source_filter.is_none()
            && let Some(package) = cached
            && r.operation_scope == UseScope::LongTerm
        {
            let handle = ContextHandle {
                package,
                owner: self.owner,
            };
            if self.check(&handle).is_ok() {
                return Ok(BuildOutcome::Ready(handle));
            }
        }
        let mut result = if let Some(ref hint) = selected_subject {
            let mut coref_query = r.query.clone();
            coref_query.lexical.query.text = format!("{} {hint}", coref_query.lexical.query.text);
            self.hybrid.search(&coref_query, semantic_provider)?
        } else {
            self.hybrid.search(&r.query, semantic_provider)?
        };
        let evidence_allowed = |reference: &EvidenceRef, scope: &UseScope| -> bool {
            let Some(filter) = source_filter else {
                return true;
            };
            self.sources
                .evidence_inputs(reference, scope, 63)
                .is_ok_and(|inputs| {
                    !inputs.is_empty()
                        && inputs.iter().all(|input| {
                            self.sources
                                .current(&input.reference.source, &input.stored_scope)
                                .is_ok_and(|record| {
                                    record.revision == input.reference.source_revision
                                        && filter(&record)
                                })
                        })
                })
        };
        if source_filter.is_some() {
            let retrieval_scope = &r.query.lexical.query.use_scope;
            result
                .evidence
                .retain(|e| evidence_allowed(&e.reference, retrieval_scope));
            result.facts.retain(|g| {
                g.primary.iter().chain(&g.conflicts).all(|f| {
                    !f.claim.body.evidence.is_empty()
                        && f.claim
                            .body
                            .evidence
                            .iter()
                            .all(|ev| evidence_allowed(ev, retrieval_scope))
                })
            });
            result.tasks.retain(|t| {
                !t.task.sources.is_empty()
                    && t.task
                        .sources
                        .iter()
                        .chain(&t.context_evidence)
                        .all(|ev| evidence_allowed(ev, retrieval_scope))
            });
            result.events.retain(|e| {
                let refs = e.supporting_evidence();
                !refs.is_empty() && refs.iter().all(|ev| evidence_allowed(ev, retrieval_scope))
            });
        }
        let mut units = vec![self.unit(
            vec![],
            vec![],
            vec![r.question.clone()],
            &r.question_scope,
            true,
        )?];
        for input in &r.selected_inputs {
            units.push(self.unit(
                vec![],
                vec![],
                vec![input.reference.clone()],
                &input.stored_scope,
                true,
            )?);
        }
        if vague
            && r.selected_inputs.is_empty()
            && r.query.lexical.query.project_hint.is_none()
            && r.query.task_ids.is_empty()
            && r.query.object_ids.is_empty()
        {
            return Ok(BuildOutcome::Clarification {
                message: "请确认所指工作的名称或所属项目。".into(),
                query_id: id,
                revision,
            });
        }
        let context_revision = current
            .as_ref()
            .filter(|v| v.freshness == ContextFreshness::Current)
            .map(|v| v.snapshot.revision.clone());
        if let Some(view) = &current
            && view.freshness == ContextFreshness::Current
        {
            let same_project = view.snapshot.current_project == r.query.lexical.query.project_hint;
            let scope = &r.current_context.as_ref().unwrap().use_scope;
            if same_project
                && view
                    .evidence
                    .iter()
                    .all(|ev| evidence_allowed(ev, scope))
            {
                units.push(self.unit(vec![ContextFact{revision:view.snapshot.revision.clone(),text:string(&json!({"type":"current_context","project":view.snapshot.current_project,"task":view.snapshot.current_task,"object":view.snapshot.current_object,"goal":view.snapshot.goal,"unknowns":view.snapshot.unknowns,"adds_independent_support":false}))?,sources:view.evidence.iter().map(|e|e.source.clone()).collect(),confirmed_by_user:false,verification_scopes:vec![]}],vec![],view.evidence.clone(),scope,vague)?);
            }
        }
        let retrieval_scope = &r.query.lexical.query.use_scope;
        for group in &result.facts {
            let mut facts = vec![];
            let mut refs = vec![];
            let mut revisions = vec![];
            if group
                .primary
                .as_ref()
                .is_some_and(|f| f.claim.body.predicate == RULE_PREDICATE)
            {
                continue;
            }
            for f in group.primary.iter().chain(&group.conflicts) {
                facts.push(ContextFact{revision:f.claim.revision.clone(),text:string(&json!({"predicate":f.claim.body.predicate,"fields":f.claim.body.fields,"valid":f.claim.body.valid,"change":f.claim.change}))?,sources:f.claim.body.evidence.iter().map(|e|e.source.clone()).collect(),confirmed_by_user:f.claim.body.confirmed_by_user,verification_scopes:f.claim.body.verifications.iter().map(|v|string(&v.scope)).collect::<Result<_,_>>()?});
                refs.extend(f.claim.body.evidence.clone());
                revisions.push(f.claim.revision.clone());
            }
            let mut unit = self.unit(facts, vec![], refs, retrieval_scope, true)?;
            if !group.conflicts.is_empty() {
                unit.conflicts.push(revisions);
            }
            units.push(unit);
        }
        let mut task_heads = vec![];
        for task in &result.tasks {
            let head = self
                .hybrid
                .task_current_token(task.task.task_id, retrieval_scope)?;
            if r.query.lexical.query.mode() == QueryMode::Current && head != task.task.revision {
                return Err(RetrievalError::Stale);
            }
            task_heads.push((task.task.task_id, retrieval_scope.clone(), head));
            let mandatory = r.query.task_ids.iter().any(|id| {
                self.hybrid
                    .task_current_token(*id, retrieval_scope)
                    .is_ok_and(|t| t.entity_id == task.task.task_id)
            });
            units.push(self.task_unit(task, retrieval_scope, mandatory)?);
        }
        if let Some(view) = &current
            && view.freshness == ContextFreshness::Current
            && view.snapshot.current_project == r.query.lexical.query.project_hint
            && let Some(id) = view.snapshot.current_task
            && let Some(read) = &r.current_context
            && read.use_scope != *retrieval_scope
        {
            let task = self.hybrid.current_task(id, &read.use_scope)?;
            if task
                .task
                .sources
                .iter()
                .chain(&task.context_evidence)
                .all(|ev| evidence_allowed(ev, &read.use_scope))
            {
                task_heads.push((
                    task.task.task_id,
                    read.use_scope.clone(),
                    self.hybrid.task_current_token(id, &read.use_scope)?,
                ));
                units.push(self.task_unit(&task, &read.use_scope, true)?);
            }
        }
        for event in &result.events {
            let refs = event.supporting_evidence();
            let work = ContextWorkEvent {
                id: event.id,
                actor: event.contribution.actor,
                object: event.command.object.clone(),
                stage: tag(&event.event.stage)?,
                evidence_level: tag(&event.event.level)?,
                contribution: tag(&event.contribution.kind)?,
                contribution_extent: event.contribution.extent.clone(),
                verification_scope: event.verification_scope.as_ref().map(tag).transpose()?,
                occurred: event.occurred.clone(),
                known_at: event.known_at.clone(),
                sources: refs.iter().map(|r| r.source.clone()).collect(),
                related: event.command.links.iter().map(|l| l.previous).collect(),
            };
            units.push(self.unit(
                vec![],
                vec![work],
                refs,
                retrieval_scope,
                r.query.work_events.contains(&event.id),
            )?);
        }
        let mut rule_context = r.rule_context.clone();
        rule_context.project = r.query.lexical.query.project_hint;
        let relevant_text =
            result
                .evidence
                .iter()
                .fold(r.query.lexical.query.text.clone(), |mut text, e| {
                    text.push_str(&e.exact_text);
                    text
                });
        let mut rule_refs = vec![];
        let mut gaps = result.gaps.clone();
        let mut scopes = vec![retrieval_scope.clone()];
        if r.operation_scope != *retrieval_scope {
            scopes.push(r.operation_scope.clone());
        }
        let mut applicable = vec![];
        let mut term_ranks: BTreeMap<String, u32> = BTreeMap::new();
        for scope in scopes {
            match self.memory.applicable_rules(
                &rule_context,
                r.query.valid_at.clone(),
                r.query.known_at.clone(),
                &scope,
            ) {
                Ok(rules) => {
                    for rule in rules {
                        if !rule.fact.claim.body.evidence.is_empty()
                            && !rule
                                .fact
                                .claim
                                .body
                                .evidence
                                .iter()
                                .all(|ev| evidence_allowed(ev, &scope))
                        {
                            gaps.push(gap("scoped_rule_evidence_unavailable"));
                            continue;
                        }
                        let rank = rule.specificity
                            + if rule.command.intent == LearningIntent::ThisRun {
                                16
                            } else {
                                0
                            };
                        if let RuleValue::Term { expression, .. } = &rule.command.value {
                            if !relevant_text.contains(expression) {
                                continue;
                            }
                            term_ranks
                                .entry(expression.clone())
                                .and_modify(|old| *old = (*old).max(rank))
                                .or_insert(rank);
                        }
                        applicable.push((rule, scope.clone(), rank));
                    }
                }
                Err(_) => gaps.push(gap("scoped_rule_evidence_unavailable")),
            }
        }
        let mut meanings: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (rule, _, rank) in &applicable {
            if let RuleValue::Term {
                expression,
                meaning,
            } = &rule.command.value
                && term_ranks.get(expression) == Some(rank)
            {
                meanings
                    .entry(expression.clone())
                    .or_default()
                    .insert(meaning.clone());
            }
        }
        if let Some((term, _)) = meanings.iter().find(|(_, values)| values.len() > 1) {
            return Ok(BuildOutcome::Clarification {
                message: format!("请确认“{term}”在本次工作中的含义。"),
                query_id: id,
                revision,
            });
        }
        for (rule, scope, rank) in applicable {
            if let RuleValue::Term { expression, .. } = &rule.command.value
                && term_ranks.get(expression) != Some(&rank)
            {
                continue;
            }
            rule_refs.push((
                rule.fact.claim.revision.clone(),
                rule.fact.head_revision.clone(),
                scope.clone(),
            ));
            units.push(self.unit(vec![ContextFact{revision:rule.fact.claim.revision.clone(),text:string(&json!({"type":"scoped_rule","value":rule.command.value,"scope":rule.command.scope,"valid":rule.command.valid,"intent":rule.command.intent,"applicability_rank":rank,"runtime_constraint":rule.command.intent==LearningIntent::ThisRun}))?,sources:rule.fact.claim.body.evidence.iter().map(|e|e.source.clone()).collect(),confirmed_by_user:true,verification_scopes:vec![]}],vec![],rule.fact.claim.body.evidence.clone(),&scope,true)?);
        }
        if result.evidence.len() > 1 {
            let group_prior = compute_group_priors(&result.evidence);
            let passages: Vec<crate::recall_rank::Passage<'_>> = result
                .evidence
                .iter()
                .map(|e| crate::recall_rank::Passage {
                    text: &e.exact_text,
                    group: &e.canonical_group,
                    prior: group_prior
                        .get(e.canonical_group.as_str())
                        .copied()
                        .unwrap_or(e.reciprocal_rank),
                    explicit: false,
                })
                .collect();
            let question_day = memoweave_domain::calendar::occurrence_day(
                &OccurrenceTime::Known {
                    at: r.query.valid_at.clone(),
                },
            );
            let source_days: Vec<Option<chrono::NaiveDate>> = result
                .evidence
                .iter()
                .map(|e| {
                    self.sources
                        .current(&e.reference.source, retrieval_scope)
                        .ok()
                        .and_then(|rec| {
                            memoweave_domain::calendar::occurrence_day(&rec.time.occurred)
                                .or_else(|| {
                                    self.sources
                                        .imported_modified_at(&e.reference.source)
                                        .and_then(|at| {
                                            memoweave_domain::calendar::occurrence_day(
                                                &OccurrenceTime::Known { at },
                                            )
                                        })
                                })
                        })
                })
                .collect();
            let order = crate::recall_rank::rank_temporal_passages(
                &r.query.lexical.query.text,
                &passages,
                question_day,
                &source_days,
            );
            let mut slots: Vec<Option<_>> = result.evidence.into_iter().map(Some).collect();
            result.evidence = order.into_iter().filter_map(|i| slots[i].take()).collect();
        }
        let window_chars = match result.evidence.len() {
            0..=3 => 1200,
            4..=8 => 600,
            _ => 450,
        };
        for e in &result.evidence {
            let (reference, partial) =
                self.context_reference(&e.reference, retrieval_scope, window_chars)?;
            let mut evidence = self.unit(
                vec![],
                vec![],
                vec![reference.clone()],
                retrieval_scope,
                false,
            )?;
            if partial
                && let Some(selected) = evidence
                    .evidence
                    .iter_mut()
                    .find(|e| e.reference == reference)
            {
                let note = "仅提供匹配处附近的有界原文，未读取完整资料；不能据此作全文完整性结论。";
                selected.uncertainty = Some(
                    selected
                        .uncertainty
                        .as_ref()
                        .map_or_else(|| note.into(), |s| format!("{s} {note}")),
                );
            }
            units.push(evidence);
        }
        units.sort_by_key(|u| !u.mandatory);
        let mut expires = state.now.clone();
        expires.utc += chrono::Duration::seconds(300);
        if vague
            && let Some(view) = &current
            && view.snapshot.expires_at.utc < expires.utc
        {
            expires = view.snapshot.expires_at.clone();
        }
        let mut package = ContextPackage {
            temporal_basis: Some(ContextTimeBasis {
                valid_at: r.query.valid_at.clone(),
                known_at: r.query.known_at.clone(),
            }),
            work_events: vec![],
            schema_version: 1,
            package_id: RunId::new(),
            query_id: id,
            query_revision: revision,
            mode: r.query.lexical.query.mode(),
            goal: r.query.lexical.query.text.clone(),
            project: r.query.lexical.query.project_hint,
            facts: vec![],
            evidence: vec![],
            gaps,
            conflicts: vec![],
            token_measure: TokenMeasure::ConservativeByteBound {
                maximum_tokens: 12000,
            },
            created_at: state.now.clone(),
            expires_at: expires,
            epochs: state.epochs.clone(),
            memory_seq: state.memory_seq,
            use_scope: r.operation_scope.clone(),
        };
        let mut inputs = vec![];
        let mut omitted = 0;
        for unit in units {
            let mut candidate = package.clone();
            candidate.facts.extend(unit.facts);
            candidate.work_events.extend(unit.events);
            candidate.conflicts.extend(unit.conflicts);
            for e in unit.evidence {
                if !candidate
                    .evidence
                    .iter()
                    .any(|old| old.reference == e.reference)
                {
                    candidate.evidence.push(e);
                }
            }
            if candidate.evidence.len() > 64
                || encoded_bound(&candidate)?.saturating_add(256) > r.token_budget
            {
                if unit.mandatory {
                    return Ok(BuildOutcome::StagedRetrieval{reason:"关键日期、否定、约束或冲突证据无法整体放入预算，需分阶段读取；没有截断关键事实。".into(),query_id:id,revision});
                }
                omitted += 1;
                continue;
            }
            package = candidate;
            for input in unit.inputs {
                if !inputs.iter().any(|i: &ContextInput| {
                    i.reference == input.reference && i.stored_scope == input.stored_scope
                }) {
                    inputs.push(input);
                }
            }
        }
        if omitted > 0 {
            package
                .gaps
                .push(gap("additional_material_requires_staged_retrieval"));
        }
        let bound = encoded_bound(&package)?;
        package.token_measure = TokenMeasure::ConservativeByteBound {
            maximum_tokens: bound,
        };
        let body = string(&package)?;
        if body.len() > bound as usize || bound > r.token_budget {
            return Err(RetrievalError::Invalid);
        }
        let mut unique = BTreeSet::new();
        let bindings = inputs
            .iter()
            .filter(|i| {
                unique.insert((
                    i.reference.source.idempotency_key(),
                    i.reference.source_revision.revision_id.to_string(),
                ))
            })
            .map(|i| BoundModelInput {
                source: i.reference.source.clone(),
                revision: i.reference.source_revision.clone(),
            })
            .collect();
        let metered = counter
            .count(
                &body,
                ModelJobPermit {
                    job: JobId::new(),
                    epochs: state.epochs.clone(),
                    use_scope: r.operation_scope.clone(),
                    inputs: bindings,
                },
            )
            .map_err(|_| RetrievalError::Unavailable)?;
        if metered.tokens > r.token_budget {
            return Ok(BuildOutcome::StagedRetrieval {
                reason: "实际本地词表计量超出预算。".into(),
                query_id: id,
                revision,
            });
        }
        // Scoped rules are also in hybrid's fact set when relevant; retain their current heads explicitly.
        for (revision, head, scope) in &rule_refs {
            if !self
                .memory
                .head_revision(revision.entity_id, scope)
                .is_ok_and(|r| r == *head)
            {
                return Err(RetrievalError::Stale);
            }
        }
        let handle = ContextHandle {
            package: package.package_id,
            owner: self.owner,
        };
        let mut selected = result;
        task_heads.retain(|(id, _, _)| package.facts.iter().any(|f| f.revision.entity_id == *id));
        selected.facts.retain(|g| {
            g.primary
                .iter()
                .chain(&g.conflicts)
                .any(|f| package.facts.iter().any(|p| p.revision == f.claim.revision))
        });
        selected
            .tasks
            .retain(|t| package.facts.iter().any(|f| f.revision == t.task.revision));
        selected
            .events
            .retain(|e| package.work_events.iter().any(|w| w.id == e.id));
        selected
            .evidence
            .retain(|e| package.evidence.iter().any(|p| p.reference == e.reference));
        {
            let mut cache = self.cache.lock().map_err(|_| RetrievalError::Persistence)?;
            if cache.entries.len() >= 64
                && let Some(old) = cache.entries.keys().next().copied()
            {
                cache.entries.remove(&old);
            }
            cache.entries.insert(
                handle.package,
                CacheEntry {
                    request: r.clone(),
                    package,
                    inputs,
                    clarification_inputs: vec![],
                    hybrid_query: r.query.clone(),
                    hybrid: selected,
                    state,
                    context_read: r.current_context.clone(),
                    context_revision,
                    metered,
                    request_hash,
                    rule_heads: rule_refs,
                    task_heads,
                },
            );
        }
        self.check(&handle)?;
        Ok(BuildOutcome::Ready(handle))
    }
    fn check_entry(&self, e: &CacheEntry) -> Result<(), RetrievalError> {
        let state = (self.authority)();
        if state.epochs != e.state.epochs
            || state.foreground_generation != e.state.foreground_generation
            || state.now.utc >= e.package.expires_at.utc
            || !self.request_live(&e.request, &state)
        {
            return Err(RetrievalError::Stale);
        }
        self.hybrid.check_result(&e.hybrid_query, &e.hybrid)?;
        for (id, scope, head) in &e.task_heads {
            if !self
                .hybrid
                .task_current_token(*id, scope)
                .is_ok_and(|h| h == *head)
                || self.hybrid.current_task(*id, scope).is_err()
            {
                return Err(RetrievalError::Stale);
            }
        }
        for (revision, head, scope) in &e.rule_heads {
            if !self
                .memory
                .head_revision(revision.entity_id, scope)
                .is_ok_and(|h| h == *head)
                || self.memory.read_rule(revision, scope, false).is_err()
            {
                return Err(RetrievalError::Stale);
            }
        }
        for group in &e.hybrid.facts {
            for f in group.primary.iter().chain(&group.conflicts) {
                if !self
                    .memory
                    .head_revision(
                        f.claim.revision.entity_id,
                        &e.hybrid_query.lexical.query.use_scope,
                    )
                    .is_ok_and(|h| h == f.head_revision)
                {
                    return Err(RetrievalError::Stale);
                }
            }
        }
        for input in &e.inputs {
            if !narrowing(&input.stored_scope, &e.package.use_scope)
                || self
                    .sources
                    .resolve(&input.reference, &input.stored_scope)
                    .is_err()
            {
                return Err(RetrievalError::Stale);
            }
        }
        for input in &e.clarification_inputs {
            if !self
                .sources
                .resolve(&input.reference, &input.stored_scope)
                .is_ok_and(|r| r.current_revision == input.reference.source_revision)
            {
                return Err(RetrievalError::Stale);
            }
        }
        if let Some(read) = &e.context_read {
            let view = self.tracker.read(read).map_err(|_| RetrievalError::Stale)?;
            if view.as_ref().map(|v| &v.snapshot.revision) != e.context_revision.as_ref()
                || e.context_revision.is_some()
                    && view
                        .as_ref()
                        .is_none_or(|v| v.freshness != ContextFreshness::Current)
            {
                return Err(RetrievalError::Stale);
            }
        }
        Ok(())
    }
    pub fn check(&self, h: &ContextHandle) -> Result<(), RetrievalError> {
        if h.owner != self.owner {
            return Err(RetrievalError::Stale);
        }
        let cache = self.cache.lock().map_err(|_| RetrievalError::Persistence)?;
        let e = cache.entries.get(&h.package).ok_or(RetrievalError::Stale)?;
        if cache
            .questions
            .get(&e.package.query_id)
            .is_none_or(|q| q.query.lexical.query.revision != e.package.query_revision)
        {
            return Err(RetrievalError::Stale);
        }
        self.check_entry(e)
    }
    pub fn materialize(&self, h: &ContextHandle) -> Result<ContextPackage, RetrievalError> {
        self.check(h)?;
        let cache = self.cache.lock().map_err(|_| RetrievalError::Persistence)?;
        cache
            .entries
            .get(&h.package)
            .map(|e| e.package.clone())
            .ok_or(RetrievalError::Stale)
    }
    pub fn serialized(&self, h: &ContextHandle) -> Result<Zeroizing<Vec<u8>>, RetrievalError> {
        let p = self.materialize(h)?;
        let bytes = Zeroizing::new(serde_json::to_vec(&p).map_err(|_| RetrievalError::Invalid)?);
        self.check(h)?;
        Ok(bytes)
    }
    /// Root has already bound these user answers to the pending execution
    /// decision. Preserve the selected background; add whole, current proofs
    /// and mint a newly metered package/query revision. No model summarization.
    pub fn supplement_clarification(
        &self,
        h: &ContextHandle,
        answers: &[ContextInput],
        counter: &dyn TextTokenCounter,
    ) -> Result<ContextHandle, RetrievalError> {
        self.check(h)?;
        if answers.is_empty() || answers.len() > 32 {
            return Err(RetrievalError::Invalid);
        }
        let mut entry = self
            .cache
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .entries
            .get(&h.package)
            .cloned()
            .ok_or(RetrievalError::Stale)?;
        let state = (self.authority)();
        let revision = entry
            .package
            .query_revision
            .checked_add(1)
            .ok_or(RetrievalError::Invalid)?;
        for answer in answers {
            // A clarification must be a user statement in this operation's
            // exact scope, never another run's answer or a quoted document.
            if answer.stored_scope != entry.package.use_scope {
                return Err(RetrievalError::Unavailable);
            }
            let resolved = self
                .sources
                .resolve(&answer.reference, &answer.stored_scope)
                .map_err(|_| RetrievalError::Unavailable)?;
            if resolved.source_kind != SourceKind::UserCorrection
                || resolved.current_revision != answer.reference.source_revision
                || resolved
                    .exact_text
                    .as_ref()
                    .is_none_or(|s| s.is_empty() || s.len() > 16384)
            {
                return Err(RetrievalError::Unavailable);
            }
            if entry.inputs.iter().any(|i| i.reference == answer.reference) {
                return Err(RetrievalError::Invalid);
            }
            let unit = self.unit(
                vec![],
                vec![],
                vec![answer.reference.clone()],
                &answer.stored_scope,
                true,
            )?;
            for input in unit.inputs {
                if !entry.inputs.iter().any(|old| {
                    old.reference == input.reference && old.stored_scope == input.stored_scope
                }) {
                    entry.inputs.push(input.clone());
                    entry.clarification_inputs.push(input);
                }
            }
            for evidence in unit.evidence {
                if !entry
                    .package
                    .evidence
                    .iter()
                    .any(|old| old.reference == evidence.reference)
                {
                    entry.package.evidence.push(evidence);
                }
            }
        }
        if entry.package.evidence.len() > 63 {
            return Err(RetrievalError::Invalid);
        }
        entry.package.package_id = RunId::new();
        entry.package.query_revision = revision;
        entry.package.created_at = state.now.clone();
        entry.state.memory_seq = state.memory_seq;
        entry.package.memory_seq = state.memory_seq;
        // Keep the existing expiry; answering cannot prolong a stale package.
        entry.request.query.lexical.query.revision = revision;
        entry.hybrid_query.lexical.query.revision = revision;
        entry.hybrid.query_revision = revision;
        let bound = encoded_bound(&entry.package)?
            .checked_add(256)
            .ok_or(RetrievalError::Invalid)?;
        if bound > entry.request.token_budget {
            return Err(RetrievalError::Unavailable);
        }
        entry.package.token_measure = TokenMeasure::ConservativeByteBound {
            maximum_tokens: bound,
        };
        let body = Zeroizing::new(string(&entry.package)?);
        if body.len() > bound as usize {
            return Err(RetrievalError::Invalid);
        }
        let mut unique = BTreeSet::new();
        let inputs = entry
            .inputs
            .iter()
            .filter(|i| {
                unique.insert((
                    i.reference.source.idempotency_key(),
                    i.reference.source_revision.revision_id,
                ))
            })
            .map(|i| BoundModelInput {
                source: i.reference.source.clone(),
                revision: i.reference.source_revision.clone(),
            })
            .collect();
        entry.metered = counter
            .count(
                &body,
                ModelJobPermit {
                    job: JobId::new(),
                    epochs: state.epochs.clone(),
                    use_scope: entry.package.use_scope.clone(),
                    inputs,
                },
            )
            .map_err(|_| RetrievalError::Unavailable)?;
        if entry.metered.tokens > entry.request.token_budget {
            return Err(RetrievalError::Unavailable);
        }
        entry.request_hash = format!("{:x}", Sha256::digest(string(&entry.request)?.as_bytes()));
        self.check_entry(&entry)?;
        self.check(h)?;
        let next = ContextHandle {
            package: entry.package.package_id,
            owner: self.owner,
        };
        let mut cache = self.cache.lock().map_err(|_| RetrievalError::Persistence)?;
        if cache
            .questions
            .get(&entry.package.query_id)
            .is_none_or(|q| q.query.lexical.query.revision != revision - 1)
        {
            return Err(RetrievalError::Stale);
        }
        cache
            .questions
            .insert(entry.package.query_id, entry.request.clone());
        cache.entries.remove(&h.package);
        cache.entries.insert(next.package, entry);
        drop(cache);
        self.check(&next)?;
        Ok(next)
    }
    pub fn inputs(&self, h: &ContextHandle) -> Result<Vec<ContextInput>, RetrievalError> {
        self.check(h)?;
        self.cache
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .entries
            .get(&h.package)
            .map(|e| e.inputs.clone())
            .ok_or(RetrievalError::Stale)
    }
    /// Root needs the original, scope-bound user input, not a guessed matching
    /// string among retrieved documents or another conversation's question.
    pub fn question_input(&self, h: &ContextHandle) -> Result<ContextInput, RetrievalError> {
        self.check(h)?;
        self.cache
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .entries
            .get(&h.package)
            .map(|e| ContextInput {
                reference: e.request.question.clone(),
                stored_scope: e.request.question_scope.clone(),
            })
            .ok_or(RetrievalError::Stale)
    }
    pub fn token_count(&self, h: &ContextHandle) -> Result<TokenCount, RetrievalError> {
        self.check(h)?;
        self.cache
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .entries
            .get(&h.package)
            .map(|e| e.metered.clone())
            .ok_or(RetrievalError::Stale)
    }
    pub fn override_project(
        &self,
        question: RunId,
        expected_revision: u32,
        project: EntityId,
    ) -> Result<BuildRequest, RetrievalError> {
        self.override_project_scope(question, expected_revision, Some(project))
    }
    pub fn project_label(&self, project: EntityId) -> Result<String, RetrievalError> {
        self.memory
            .resolve_entity(project)
            .ok()
            .filter(|e| e.entity.kind == EntityKind::Project)
            .map(|e| e.entity.name.clone())
            .ok_or(RetrievalError::Unavailable)
    }
    /// A per-question override never changes project attribution in MEM/UND.
    /// None explicitly removes foreground project/task/object associations.
    pub fn override_project_scope(
        &self,
        question: RunId,
        expected_revision: u32,
        project: Option<EntityId>,
    ) -> Result<BuildRequest, RetrievalError> {
        if project.is_some_and(|project| {
            !self
                .memory
                .resolve_entity(project)
                .is_ok_and(|e| e.entity.kind == EntityKind::Project)
        }) {
            return Err(RetrievalError::Unavailable);
        }
        let mut cache = self.cache.lock().map_err(|_| RetrievalError::Persistence)?;
        let r = cache
            .questions
            .get_mut(&question)
            .ok_or(RetrievalError::Stale)?;
        if r.query.lexical.query.revision != expected_revision {
            return Err(RetrievalError::Stale);
        }
        r.query.lexical.query.revision = expected_revision
            .checked_add(1)
            .ok_or(RetrievalError::Invalid)?;
        r.query.lexical.query.project_hint = project;
        r.query.task_ids.clear();
        r.query.object_ids.clear();
        r.current_context = None;
        Ok(r.clone())
    }
    pub fn end_run(&self, run: RunId) -> Result<(), RetrievalError> {
        let scope = UseScope::RunOnly { run_id: run };
        let mut cache = self.cache.lock().map_err(|_| RetrievalError::Persistence)?;
        cache.entries.retain(|_, e| e.package.use_scope != scope);
        cache.questions.retain(|_, r| r.operation_scope != scope);
        Ok(())
    }
    fn selected_subject_hint(&self, inputs: &[ContextInput]) -> Option<String> {
        for input in inputs {
            let Ok(record) = self
                .sources
                .current(&input.reference.source, &input.stored_scope)
            else {
                continue;
            };
            if record.display_name == "本轮对话上下文" {
                if let Ok(resolved) = self.sources.resolve(&input.reference, &input.stored_scope)
                    && let Some(text) = resolved.exact_text.as_deref()
                {
                    let terms = extract_coreference_terms(text);
                    if !terms.is_empty() {
                        return Some(terms.join(" "));
                    }
                }
            } else if !record.display_name.trim().is_empty() {
                return Some(record.display_name);
            }
        }
        None
    }
    pub fn invalidate(&self) -> Result<(), RetrievalError> {
        self.cache
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .entries
            .clear();
        Ok(())
    }
}

#[cfg(test)]
mod vague_ref_tests {
    use super::*;

    #[test]
    fn vague_work_reference_catches_generic_actions_and_preserves_concrete_entities() {
        assert!(is_vague_work_reference("这个工作下一步如何准备？"));
        assert!(is_vague_work_reference("这个后续怎么安排？"));
        assert!(is_vague_work_reference("刚才那个怎么推进？"));
        assert!(is_vague_work_reference("这个接下来如何梳理？"));
        assert!(is_vague_work_reference("当前的活怎么办？"));
        assert!(!is_vague_work_reference("这个 Q4 预算怎么调？"));
        assert!(!is_vague_work_reference("刚才说的灯塔计划下一步如何准备？"));
        assert!(!is_vague_work_reference("这个预算怎么调？"));
        assert!(!is_vague_work_reference("这个灯塔计划怎么准备？"));
        assert!(!is_vague_work_reference("你好"));
    }

    #[test]
    fn coreference_extracts_concrete_subject_terms_from_prior_turn() {
        let history = "以下是当前对话中此前的问答记录：\n用户：灯塔项目Q4预算方案是什么？\n助手：灯塔项目Q4预算已核定为180万。\n";
        let terms = extract_coreference_terms(history);
        assert!(terms.iter().any(|t| t == "灯塔" || t == "预算" || t == "q4"));
    }

    #[test]
    fn p2_09_group_prior_uses_max_with_bounded_bonus_never_exceeding_rank1_dual_channel() {
        let mk = |group: &str, rr: f64| RankedEvidence {
            project: None,
            reference: EvidenceRef {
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
                locator: EvidenceLocator::Audio {
                    start_sample: 0,
                    end_sample: 1600,
                    sample_rate: 16000,
                    channel: 0,
                },
            },
            exact_text: "text".into(),
            canonical_group: group.into(),
            reciprocal_rank: rr,
            retrievers: BTreeSet::new(),
            semantic_score: None,
        };
        let dual_rank1 = 2.0 / 61.0;
        let mut evidence = vec![mk("sharp_dual", dual_rank1)];
        // 10 mediocre rank-10 single-channel chunks from a verbose document
        for _ in 0..10 {
            evidence.push(mk("verbose_doc", 1.0 / 70.0));
        }
        // Single rank-1 single-channel hit
        evidence.push(mk("sharp_single", 1.0 / 61.0));
        let priors = compute_group_priors(&evidence);
        assert!(
            priors["verbose_doc"] < priors["sharp_dual"],
            "10 mediocre chunks ({}) must stay strictly below rank-1 dual-channel ({})",
            priors["verbose_doc"],
            priors["sharp_dual"]
        );
        assert!(
            priors["verbose_doc"] < priors["sharp_single"],
            "10 rank-10 chunks ({}) must stay below a sharp rank-1 single-channel hit ({})",
            priors["verbose_doc"],
            priors["sharp_single"]
        );
    }

    #[test]
    fn p2_09_temporal_passage_ranking_respects_question_day_and_source_days() {
        let passages = vec![
            crate::recall_rank::Passage {
                text: "2025年3月 星桥项目初期预算讨论记录。",
                group: "g_old",
                prior: 1.0 / 61.0,
                explicit: false,
            },
            crate::recall_rank::Passage {
                text: "2026年12月 星桥项目终审预算确认记录。",
                group: "g_new",
                prior: 1.0 / 61.0,
                explicit: false,
            },
        ];
        let q_day = chrono::NaiveDate::from_ymd_opt(2026, 12, 20);
        let source_days = vec![
            chrono::NaiveDate::from_ymd_opt(2025, 3, 15),
            chrono::NaiveDate::from_ymd_opt(2026, 12, 18),
        ];
        let order_march = crate::recall_rank::rank_temporal_passages(
            "2025年3月 星桥项目预算讨论",
            &passages,
            q_day,
            &source_days,
        );
        assert_eq!(order_march[0], 0, "explicit 2025-03 query must rank March passage first");

        let order_dec = crate::recall_rank::rank_temporal_passages(
            "2026年12月 星桥项目预算",
            &passages,
            q_day,
            &source_days,
        );
        assert_eq!(order_dec[0], 1, "explicit 2026-12 query must rank December passage first");
    }
}
