//! Exact local-vector ranking over current permitted sources, not business truth.
use crate::{index_generation::*, *};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{EntityKind, MemoryRepository};
use memoweave_model_gateway::*;
use memoweave_policy::UseScope;
use memoweave_storage::{CommandSpec, ModuleWriter, ReadView, StorageError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex},
};
use zeroize::{Zeroize, Zeroizing};
#[path = "semantic_cache.rs"]
mod cache;
#[path = "semantic_lifecycle.rs"]
mod lifecycle;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SemanticIndexRequest {
    pub operation: JobId,
    pub generation: RunId,
    pub document: GenerationDocument,
    pub use_scope: UseScope,
    pub processing_epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SemanticQuery {
    #[serde(default)]
    pub operation_use_scope: Option<UseScope>,
    #[serde(default)]
    pub input_use_scope: Option<UseScope>,
    pub query: QuerySpec,
    pub query_source: EvidenceRef,
    pub processing_epochs: Epochs,
    pub limit: u32,
    #[serde(default)]
    pub ephemeral_query: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VectorMetadata {
    pub document_key: String,
    pub reference: EvidenceRef,
    pub project: Option<EntityId>,
    pub token_count: u32,
}
#[derive(Clone)]
struct VectorRow {
    meta: VectorMetadata,
    vector: Vec<f32>,
}
impl Drop for VectorRow {
    fn drop(&mut self) {
        self.vector.zeroize();
        self.meta.document_key.zeroize();
    }
}
const Q15_SCALE: f32 = 32767.0;
const Q15_INV_SCALE: f64 = 1.0 / 32767.0;

pub(super) struct FlatVectorCache {
    pub(super) metas: Vec<VectorMetadata>,
    pub(super) vectors: Vec<i16>,
}
impl Drop for FlatVectorCache {
    fn drop(&mut self) {
        self.vectors.zeroize();
        for meta in &mut self.metas {
            meta.document_key.zeroize();
        }
    }
}
#[derive(Clone)]
struct DocumentEntry {
    document: GenerationDocument,
    input_hash: String,
    vectors: Vec<VectorRow>,
}
struct CachedVectors {
    generation: RunId,
    epochs: Epochs,
    projects: Option<BTreeSet<Option<EntityId>>>,
    rows: Arc<FlatVectorCache>,
}
impl Drop for DocumentEntry {
    fn drop(&mut self) {
        self.document.key.zeroize();
        self.input_hash.zeroize();
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SemanticHit {
    pub document_key: String,
    pub reference: EvidenceRef,
    pub project: Option<EntityId>,
    pub exact_text: String,
    pub score: f64,
}
impl Drop for SemanticHit {
    fn drop(&mut self) {
        self.exact_text.zeroize();
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SemanticResult {
    pub generation: RunId,
    pub space: VectorSpace,
    pub query_id: RunId,
    pub hits: Vec<SemanticHit>,
    pub compared_vectors: u64,
    pub gaps: Vec<String>,
}
pub type SemanticIndexGate = Arc<dyn Fn(&SemanticIndexRequest) -> bool + Send + Sync>;
pub type SemanticSearchGate = Arc<dyn Fn(&SemanticQuery) -> bool + Send + Sync>;
#[derive(Default)]
struct TemporarySemantic {
    generations: BTreeMap<RunId, GenerationRecord>,
    documents: BTreeMap<(RunId, String), DocumentEntry>,
    head: Option<RunId>,
}
pub struct SemanticIndex {
    writer: ModuleWriter,
    reader: ReadView,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    generation_gate: GenerationGate,
    index_gate: SemanticIndexGate,
    search_gate: SemanticSearchGate,
    edits: Mutex<()>,
    temporary: Mutex<BTreeMap<RunId, TemporarySemantic>>,
    vector_cache: Mutex<Option<CachedVectors>>,
}
fn hash<T: Serialize>(value: &T) -> Result<String, RetrievalError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|_| RetrievalError::Invalid)?)
    ))
}
fn unavailable(_: impl std::fmt::Display) -> RetrievalError {
    RetrievalError::Unavailable
}
fn persistence(_: impl std::fmt::Display) -> RetrievalError {
    RetrievalError::Persistence
}
pub fn valid_vector(vector: &[f32]) -> bool {
    vector.len() == 512
        && vector.iter().all(|v| v.is_finite())
        && (vector.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() - 1.).abs() < 0.002
}
fn encode_vector(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn decode_vector(bytes: &[u8]) -> Result<Vec<f32>, RetrievalError> {
    if bytes.len() != 2048 {
        return Err(RetrievalError::Invalid);
    }
    let vector: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect();
    if !valid_vector(&vector) {
        return Err(RetrievalError::Invalid);
    }
    Ok(vector)
}
pub(super) fn decode_vector_q15_into(bytes: &[u8], out: &mut Vec<i16>) -> Result<(), RetrievalError> {
    if bytes.len() != 2048 {
        return Err(RetrievalError::Invalid);
    }
    let mut buf = Zeroizing::new([0.0f32; 512]);
    for (dst, chunk) in buf.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *dst = f32::from_le_bytes(*chunk);
    }
    if !valid_vector(&*buf) {
        return Err(RetrievalError::Invalid);
    }
    out.extend(buf.iter().map(|&v| (v.clamp(-1.0, 1.0) * Q15_SCALE).round() as i16));
    Ok(())
}

fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x2fa1f)
}

fn is_sentence_break(c: char) -> bool {
    matches!(c, '\n' | '。' | '！' | '？' | '.' | '!' | '?' | '；' | ';' | ' ' | '\t')
}

fn estimated_bge_tokens(text: &str) -> usize {
    let mut tokens = 2usize; // [CLS] + [SEP]
    let mut ascii_run = 0usize;
    for c in text.chars() {
        if is_han(c) {
            if ascii_run > 0 {
                tokens += ascii_run.div_ceil(3);
                ascii_run = 0;
            }
            tokens += 1;
        } else if c.is_alphanumeric() {
            ascii_run += 1;
        } else {
            if ascii_run > 0 {
                tokens += ascii_run.div_ceil(3);
                ascii_run = 0;
            }
            if !c.is_whitespace() {
                tokens += 1;
            }
        }
    }
    if ascii_run > 0 {
        tokens += ascii_run.div_ceil(3);
    }
    tokens
}

pub fn smart_text_chunks(
    text: &str,
    max_chars: usize,
    max_est_tokens: usize,
) -> Result<Vec<(u32, u32, Zeroizing<String>)>, RetrievalError> {
    if text.is_empty() || text.len() > 4 << 20 || !(8..=480).contains(&max_chars) {
        return Err(RetrievalError::Invalid);
    }
    let chars: Vec<char> = text.chars().collect();
    let mut start = 0usize;
    let mut chunks = Vec::new();
    while start < chars.len() {
        let limit_end = (start + max_chars).min(chars.len());
        let mut end = start;
        let mut est_tokens = 2usize;
        let mut ascii_run = 0usize;
        while end < limit_end {
            let c = chars[end];
            let step = if is_han(c) {
                ascii_run = 0;
                1
            } else if c.is_alphanumeric() {
                ascii_run += 1;
                usize::from(ascii_run % 3 == 1)
            } else {
                ascii_run = 0;
                usize::from(!c.is_whitespace())
            };
            if end > start && est_tokens + step > max_est_tokens {
                break;
            }
            est_tokens += step;
            end += 1;
        }
        let hard_end = end.max(start + 1);
        let cut = if hard_end < chars.len() {
            let len = hard_end - start;
            let search_from = start + (len * 4) / 5;
            (search_from..hard_end)
                .rev()
                .find(|&idx| is_sentence_break(chars[idx]))
                .map(|idx| idx + 1)
                .filter(|&cand| cand > start)
                .unwrap_or(hard_end)
        } else {
            hard_end
        };
        chunks.push((
            start as u32,
            cut as u32,
            Zeroizing::new(chars[start..cut].iter().collect()),
        ));
        if chunks.len() > 4096 {
            return Err(RetrievalError::Invalid);
        }
        if cut >= chars.len() {
            break;
        }
        let span = cut - start;
        let overlap = if span > 12 { (span / 12).min(40) } else { 0 };
        start = cut - overlap;
    }
    Ok(chunks)
}
pub fn text_chunks(
    text: &str,
    maximum: usize,
) -> Result<Vec<(u32, u32, Zeroizing<String>)>, RetrievalError> {
    if text.is_empty() || text.len() > 4 << 20 || !(8..=480).contains(&maximum) {
        return Err(RetrievalError::Invalid);
    }
    let chars = text.chars().collect::<Vec<_>>();
    let overlap = (maximum / 12).min(40);
      if chars.len().saturating_sub(overlap).div_ceil(maximum - overlap) > 4096 {
          return Err(RetrievalError::Invalid);
      }
    let mut start = 0;
    let mut chunks = vec![];
    while start < chars.len() {
        let end = (start + maximum).min(chars.len());
        chunks.push((
            start as u32,
            end as u32,
            Zeroizing::new(chars[start..end].iter().collect()),
        ));
        if end == chars.len() {
            break;
        }
        start = end - overlap;
        if chunks.len() > 4096 {
            return Err(RetrievalError::Invalid);
        }
    }
    Ok(chunks)
}
struct EmbeddingContext<'a> {
    space: &'a VectorSpace,
    job: JobId,
    reference: &'a EvidenceRef,
    scope: &'a UseScope,
    epochs: &'a Epochs,
    is_query: bool,
}
fn embed(
    provider: &dyn ModelProvider,
    context: EmbeddingContext<'_>,
    text: &str,
    live: &dyn Fn() -> bool,
) -> Result<Vec<(u32, u32, VectorRow)>, RetrievalError> {
    context.space.validate()?;
    if provider.capability() != Capability::Embedding
        || provider.model_identity() != context.space.model_identity
    {
        return Err(RetrievalError::Invalid);
    }
    let initial = if context.is_query {
        text_chunks(text, 480)?
    } else {
        smart_text_chunks(text, 480, 440)?
    };
    let _ = estimated_bge_tokens("");
    let mut vectors = Vec::new();
    for batch in initial.chunks(64) {
        embed_chunk_batch(provider, &context, batch, 0, live, &mut vectors)?;
    }
    Ok(vectors)
}

fn split_chunks_in_half(
    batch: &[(u32, u32, Zeroizing<String>)],
) -> Result<Vec<(u32, u32, Zeroizing<String>)>, RetrievalError> {
    let mut out = Vec::with_capacity(batch.len() * 2);
    for (start, _end, text) in batch {
        let chars: Vec<char> = text.chars().collect();
        if chars.len() < 2 {
            return Err(RetrievalError::Invalid);
        }
        let mid = chars.len() / 2;
        let overlap = if chars.len() >= 16 { (chars.len() / 24).min(20) } else { 0 };
        let left_end = (mid + overlap).min(chars.len());
        let right_start = mid.saturating_sub(overlap);
        out.push((
            *start,
            start + left_end as u32,
            Zeroizing::new(chars[..left_end].iter().collect()),
        ));
        out.push((
            start + right_start as u32,
            start + chars.len() as u32,
            Zeroizing::new(chars[right_start..].iter().collect()),
        ));
    }
    Ok(out)
}

fn embed_chunk_batch(
    provider: &dyn ModelProvider,
    context: &EmbeddingContext<'_>,
    batch: &[(u32, u32, Zeroizing<String>)],
    depth: usize,
    live: &dyn Fn() -> bool,
    out: &mut Vec<(u32, u32, VectorRow)>,
) -> Result<(), RetrievalError> {
    if !live() {
        return Err(RetrievalError::Stale);
    }
    let EmbeddingContext {
        space,
        job,
        reference,
        scope,
        epochs,
        is_query,
    } = *context;
    let mut request = InferenceRequest {
        schema_version: 1,
        request_id: job,
        capability: Capability::Embedding,
        model_identity: space.model_identity.clone(),
        input_revision: reference.source_revision.clone(),
        source: reference.source.clone(),
        epochs: epochs.clone(),
        use_scope: scope.clone(),
        input: InferenceInput::TextBatch {
            texts: batch.iter().map(|(_, _, s)| s.to_string()).collect(),
            is_query,
        },
    };
    let result = provider.infer(&request);
    if let InferenceInput::TextBatch { texts, .. } = &mut request.input {
        texts.iter_mut().for_each(Zeroize::zeroize);
    }
    let result = result.map_err(unavailable)?;
    if result.request_id != job
        || result.model_identity != space.model_identity
        || result.input_revision != reference.source_revision
        || result.epochs != *epochs
        || result.use_scope != *scope
    {
        return Err(RetrievalError::Invalid);
    }
    if !result.warnings.is_empty() {
        if result
            .warnings
            .iter()
            .all(|w| w == "input_truncated_512_tokens")
            && depth < 7
        {
            // Truncated vectors are dropped, never indexed; split only this overflowing batch.
            let smaller = split_chunks_in_half(batch)?;
            for sub_batch in smaller.chunks(64) {
                embed_chunk_batch(provider, context, sub_batch, depth + 1, live, out)?;
            }
            return Ok(());
        }
        return Err(RetrievalError::Invalid);
    }
    let InferenceOutput::Embedding {
        vectors: batch_vectors,
        dimension,
        token_counts,
    } = result.output
    else {
        return Err(RetrievalError::Invalid);
    };
    if dimension != 512
        || batch_vectors.len() != batch.len()
        || token_counts.len() != batch.len()
    {
        return Err(RetrievalError::Invalid);
    }
    for (((start, end, _), vector), tokens) in
        batch.iter().zip(batch_vectors).zip(token_counts)
    {
        if !valid_vector(&vector) || tokens == 0 || tokens > 512 {
            return Err(RetrievalError::Invalid);
        }
        out.push((
            *start,
            *end,
            VectorRow {
                meta: VectorMetadata {
                    document_key: String::new(),
                    reference: reference.clone(),
                    project: None,
                    token_count: tokens,
                },
                vector,
            },
        ));
    }
    if !live() {
        return Err(RetrievalError::Stale);
    }
    Ok(())
}
impl SemanticIndex {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        generation_gate: GenerationGate,
        index_gate: SemanticIndexGate,
        search_gate: SemanticSearchGate,
    ) -> Self {
        Self {
            writer,
            reader,
            sources,
            memory,
            generation_gate,
            index_gate,
            search_gate,
            edits: Mutex::new(()),
            temporary: Mutex::new(BTreeMap::new()),
            vector_cache: Mutex::new(None),
        }
    }
    fn generation(&self, id: RunId, scope: &UseScope) -> Result<GenerationRecord, RetrievalError> {
        let record = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(persistence)?
                .get(run_id)
                .and_then(|s| s.generations.get(&id))
                .cloned()
                .ok_or(RetrievalError::Unavailable)?
        } else {
            let raw = self
                .reader
                .query(|c| {
                    c.query_row(
                        "SELECT record_json FROM ret_generations WHERE generation_id=?1",
                        [id.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(unavailable)?;
            serde_json::from_str(&raw).map_err(persistence)?
        };
        if record.plan.use_scope != *scope {
            return Err(RetrievalError::Unavailable);
        }
        Ok(record)
    }
    pub fn begin(&self, plan: GenerationPlan) -> Result<(), RetrievalError> {
        plan.space.validate()?;
        if plan.processing_epochs.validate().is_err()
            || plan.expected_documents == 0
            || plan.expected_documents > 1_000_000
            || plan.expected_manifest_sha256.len() != 64
            || !(self.generation_gate)(&plan)
        {
            return Err(RetrievalError::Unavailable);
        }
        let _edit = self.edits.lock().map_err(persistence)?;
        if let Ok(old) = self.generation(plan.generation, &plan.use_scope) {
            return if hash(&old.plan)? == hash(&plan)? {
                Ok(())
            } else {
                Err(RetrievalError::Stale)
            };
        }
        let record = GenerationRecord {
            plan: plan.clone(),
            state: GenerationState::Building,
        };
        if let UseScope::RunOnly { run_id } = plan.use_scope {
            let mut runs = self.temporary.lock().map_err(persistence)?;
            if runs.len() >= 64 && !runs.contains_key(&run_id) {
                return Err(RetrievalError::Unavailable);
            }
            let state = runs.entry(run_id).or_default();
            if state.generations.len() >= 4 {
                return Err(RetrievalError::Unavailable);
            }
            if !(self.generation_gate)(&plan) {
                return Err(RetrievalError::Stale);
            }
            state.generations.insert(plan.generation, record);
            return Ok(());
        }
        self.writer
            .command(
                &CommandSpec {
                    idempotency_key: format!("ret:gen:begin:{}", plan.generation),
                    input_hash: hash(&plan)?,
                    epochs: plan.processing_epochs.clone(),
                    compare_and_swap: vec![],
                },
                || {
                    if (self.generation_gate)(&plan) {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("generation_changed".into()))
                    }
                },
                |tx| {
                    tx.execute(
                        "INSERT INTO ret_generations VALUES(?1,?2)",
                        rusqlite::params![
                            plan.generation.to_string(),
                            serde_json::to_string(&record).unwrap()
                        ],
                    )?;
                    Ok(json!({"generation":plan.generation}))
                },
            )
            .map_err(persistence)?;
        Ok(())
    }
    fn index_live(&self, request: &SemanticIndexRequest) -> bool {
        (self.index_gate)(request)
            && self
                .sources
                .current(&request.document.reference.source, &request.use_scope)
                .is_ok_and(|s| s.revision == request.document.reference.source_revision)
    }
    fn reusable_vectors(
        &self,
        request: &SemanticIndexRequest,
        space: &VectorSpace,
        input_hash: &str,
    ) -> Result<Option<Vec<VectorRow>>, RetrievalError> {
        let mut candidate_gens: Vec<String> = Vec::new();
        if let Ok(active_gen) = self.active(&UseScope::LongTerm)
            && active_gen.plan.generation != request.generation
            && active_gen.plan.space == *space
        {
            candidate_gens.push(active_gen.plan.generation.to_string());
        }
        // Also allow reusing unchanged vectors from recently retired long-term generations
        // of the exact same VectorSpace (e.g., immediately after single-source deletion).
        let matching_docs = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT d.generation_id, g.record_json FROM ret_semantic_documents d
                     JOIN ret_generations g ON g.generation_id = d.generation_id
                     WHERE d.document_key=?1 AND d.input_hash=?2 AND d.generation_id!=?3",
                    rusqlite::params![
                        request.document.key,
                        input_hash,
                        request.generation.to_string()
                    ],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(persistence)?;
        for (gen_id, raw_record) in matching_docs {
            if !candidate_gens.contains(&gen_id)
                && let Ok(record) = serde_json::from_str::<GenerationRecord>(&raw_record)
                && record.plan.use_scope == UseScope::LongTerm
                && record.plan.space == *space
            {
                candidate_gens.push(gen_id);
            }
        }
        for prev_gen in candidate_gens {
            let existing_hash: Option<String> = match self.reader.query(|c| {
                c.query_row(
                    "SELECT input_hash FROM ret_semantic_documents WHERE generation_id=?1 AND document_key=?2",
                    rusqlite::params![prev_gen, request.document.key],
                    |r| r.get::<_, String>(0),
                )
            }) {
                Ok(h) => Some(h),
                Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => None,
                Err(_) => return Err(RetrievalError::Persistence),
            };
            if existing_hash.as_deref() != Some(input_hash) {
                continue;
            }
            let rows = self
                .reader
                .query(|c| {
                    c.query_map(
                        "SELECT metadata_json, vector FROM ret_embeddings WHERE generation_id=?1 AND document_key=?2 ORDER BY chunk_number",
                        rusqlite::params![prev_gen, request.document.key],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                    )
                })
                .map_err(persistence)?;
            if rows.is_empty() {
                continue;
            }
            let mut vectors = Vec::with_capacity(rows.len());
            let mut valid = true;
            for (raw_meta, bytes) in rows {
                let meta: VectorMetadata = serde_json::from_str(&raw_meta).map_err(persistence)?;
                if meta.document_key != request.document.key {
                    valid = false;
                    break;
                }
                vectors.push(VectorRow {
                    meta,
                    vector: decode_vector(&bytes)?,
                });
            }
            if valid && !vectors.is_empty() {
                return Ok(Some(vectors));
            }
        }
        Ok(None)
    }

    pub fn upsert(
        &self,
        request: &SemanticIndexRequest,
        provider: &dyn ModelProvider,
    ) -> Result<usize, RetrievalError> {
        self.upsert_with_reuse(request, provider, false)
    }

    pub fn upsert_with_reuse(
        &self,
        request: &SemanticIndexRequest,
        provider: &dyn ModelProvider,
        reuse_unchanged: bool,
    ) -> Result<usize, RetrievalError> {
        if request.document.key.is_empty()
            || request.document.key.len() > 512
            || request.processing_epochs.validate().is_err()
            || !self.index_live(request)
        {
            return Err(RetrievalError::Unavailable);
        }
        let generation = self.generation(request.generation, &request.use_scope)?;
        if generation.state == GenerationState::Retired
            || generation.plan.processing_epochs != request.processing_epochs
            || !(self.generation_gate)(&generation.plan)
        {
            return Err(RetrievalError::Stale);
        }
        if request.document.project.is_some_and(|id| {
            !self
                .memory
                .resolve_entity(id)
                .is_ok_and(|e| e.entity.kind == EntityKind::Project)
        }) {
            return Err(RetrievalError::Unavailable);
        }
        let input_hash = hash(&(
            &request.document,
            &request.use_scope,
            &generation.plan.space,
        ))?;
        let exists = if let UseScope::RunOnly { run_id } = &request.use_scope {
            self.temporary
                .lock()
                .map_err(persistence)?
                .get(run_id)
                .and_then(|r| {
                    r.documents
                        .get(&(request.generation, request.document.key.clone()))
                })
                .map(|d| (d.input_hash.clone(), d.vectors.len()))
        } else {
            let rows=self.reader.query(|c|c.query_map("SELECT input_hash,(SELECT count(*) FROM ret_embeddings WHERE generation_id=?1 AND document_key=?2) FROM ret_semantic_documents WHERE generation_id=?1 AND document_key=?2",rusqlite::params![request.generation.to_string(),request.document.key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)? as usize)))).map_err(persistence)?;
            rows.first().cloned()
        };
        if let Some((old, n)) = exists {
            return if old == input_hash && self.index_live(request) {
                Ok(n)
            } else {
                Err(RetrievalError::Stale)
            };
        }
        if generation.state != GenerationState::Building {
            return Err(RetrievalError::Stale);
        }
        let resolved = self
            .sources
            .resolve(&request.document.reference, &request.use_scope)
            .map_err(unavailable)?;
        let text = Zeroizing::new(resolved.exact_text.ok_or(RetrievalError::Invalid)?);
        let vectors = if reuse_unchanged
            && request.use_scope == UseScope::LongTerm
            && let Some(reused) =
                self.reusable_vectors(request, &generation.plan.space, &input_hash)?
        {
            reused
        } else {
            let EvidenceLocator::Text {
                unit, start_char, ..
            } = &request.document.reference.locator
            else {
                return Err(RetrievalError::Invalid);
            };
            let output = embed(
                provider,
                EmbeddingContext {
                    space: &generation.plan.space,
                    job: request.operation,
                    reference: &request.document.reference,
                    scope: &request.use_scope,
                    epochs: &request.processing_epochs,
                    is_query: false,
                },
                &text,
                &|| self.index_live(request),
            )?;
            output
                .into_iter()
                .map(|(start, end, mut row)| {
                    row.meta.document_key = request.document.key.clone();
                    row.meta.project = request.document.project;
                    row.meta.reference.locator = EvidenceLocator::Text {
                        unit: unit.clone(),
                        start_char: start_char + start,
                        end_char: start_char + end,
                    };
                    row
                })
                .collect::<Vec<_>>()
        };
        let count = vectors.len();
        let _edit = self.edits.lock().map_err(persistence)?;
        if !self.index_live(request)
            || self
                .generation(request.generation, &request.use_scope)?
                .state
                != GenerationState::Building
        {
            return Err(RetrievalError::Stale);
        }
        if let UseScope::RunOnly { run_id } = &request.use_scope {
            let mut runs = self.temporary.lock().map_err(persistence)?;
            let state = runs.get_mut(run_id).ok_or(RetrievalError::Unavailable)?;
            if state.documents.len() >= 4096
                || state
                    .documents
                    .values()
                    .map(|d| d.vectors.len())
                    .sum::<usize>()
                    + count
                    > 16384
            {
                return Err(RetrievalError::Unavailable);
            }
            state.documents.insert(
                (request.generation, request.document.key.clone()),
                DocumentEntry {
                    document: request.document.clone(),
                    input_hash,
                    vectors,
                },
            );
            return Ok(count);
        }
        self.writer.command(&CommandSpec{idempotency_key:format!("ret:gen:document:{}:{}",request.generation,hash(&request.document.key)?),input_hash:input_hash.clone(),epochs:request.processing_epochs.clone(),compare_and_swap:vec![]},||if self.index_live(request){Ok(())}else{Err(StorageError::Rejected("embedding_source_changed".into()))},|tx|{
            tx.execute("INSERT INTO ret_semantic_documents VALUES(?1,?2,?3,?4)",rusqlite::params![request.generation.to_string(),request.document.key,serde_json::to_string(&request.document).unwrap(),input_hash])?;
            for (i,row) in vectors.iter().enumerate(){tx.execute("INSERT INTO ret_embeddings(generation_id,document_key,chunk_number,project_id,metadata_json,vector) VALUES(?1,?2,?3,?4,?5,?6)",rusqlite::params![request.generation.to_string(),request.document.key,i as i64,row.meta.project.map(|id|id.to_string()),serde_json::to_string(&row.meta).unwrap(),encode_vector(&row.vector)])?;}
            Ok(json!({"generation":request.generation,"chunks":count}))
        }).map_err(persistence)?;
        Ok(count)
    }
    pub fn activate(&self, id: RunId, scope: &UseScope) -> Result<(), RetrievalError> {
        let _edit = self.edits.lock().map_err(persistence)?;
        let mut record = self.generation(id, scope)?;
        if record.state == GenerationState::Active {
            return Ok(());
        }
        if record.state != GenerationState::Building || !(self.generation_gate)(&record.plan) {
            return Err(RetrievalError::Stale);
        }
        let documents = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(persistence)?
                .get(run_id)
                .unwrap()
                .documents
                .iter()
                .filter(|((g, _), _)| *g == id)
                .map(|(_, d)| d.document.clone())
                .collect::<Vec<_>>()
        } else {
            self.reader.query(|c|c.query_map("SELECT metadata_json FROM ret_semantic_documents WHERE generation_id=?1 ORDER BY document_key",[id.to_string()],|r|r.get::<_,String>(0))).map_err(persistence)?.into_iter().map(|s|serde_json::from_str(&s).map_err(persistence)).collect::<Result<Vec<GenerationDocument>,_>>()?
        };
        if documents.len() as u64 != record.plan.expected_documents
            || generation_manifest(&documents)? != record.plan.expected_manifest_sha256
        {
            return Err(RetrievalError::Stale);
        }
        let mut references = BTreeMap::new();
        for document in &documents {
            references
                .entry(hash(&document.reference)?)
                .or_insert(&document.reference);
        }
        let live = || {
            (self.generation_gate)(&record.plan)
                && references.values().all(|reference| {
                    self.sources
                        .resolve(reference, scope)
                        .is_ok_and(|v| v.current_revision == reference.source_revision)
                })
        };
        if !live() {
            return Err(RetrievalError::Unavailable);
        }
        record.state = GenerationState::Active;
        if let UseScope::RunOnly { run_id } = scope {
            let mut runs = self.temporary.lock().map_err(persistence)?;
            let state = runs.get_mut(run_id).unwrap();
            if let Some(old) = state.head {
                state.generations.get_mut(&old).unwrap().state = GenerationState::Retired;
            }
            state.generations.insert(id, record);
            state.head = Some(id);
            return Ok(());
        }
        self.writer.command(&CommandSpec{idempotency_key:format!("ret:gen:activate:{id}"),input_hash:hash(&record.plan)?,epochs:record.plan.processing_epochs.clone(),compare_and_swap:vec![]},||if live(){Ok(())}else{Err(StorageError::Rejected("generation_activation_changed".into()))},|tx|{
            let old=tx.query_map("SELECT generation_id FROM ret_generation_heads WHERE scope_key=?1",[scope_key(scope)],|r|r.get::<_,String>(0))?;
            if let Some(old)=old.first(){let raw:String=tx.query_row("SELECT record_json FROM ret_generations WHERE generation_id=?1",[old],|r|r.get(0))?;let mut retired:GenerationRecord=serde_json::from_str(&raw).unwrap();retired.state=GenerationState::Retired;tx.execute("UPDATE ret_generations SET record_json=?1 WHERE generation_id=?2",rusqlite::params![serde_json::to_string(&retired).unwrap(),old])?;}
            tx.execute("UPDATE ret_generations SET record_json=?1 WHERE generation_id=?2",rusqlite::params![serde_json::to_string(&record).unwrap(),id.to_string()])?;
            tx.execute("INSERT INTO ret_generation_heads VALUES(?1,?2) ON CONFLICT(scope_key) DO UPDATE SET generation_id=excluded.generation_id",rusqlite::params![scope_key(scope),id.to_string()])?;tx.emit("retrieval.generation.activated",json!({"generation":id,"space":record.plan.space.model_identity}))?;Ok(json!({"generation":id}))
        }).map_err(persistence)?;
        Ok(())
    }
    pub fn active(&self, scope: &UseScope) -> Result<GenerationRecord, RetrievalError> {
        let id = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(persistence)?
                .get(run_id)
                .and_then(|s| s.head)
                .ok_or(RetrievalError::Unavailable)?
        } else {
            let value = self
                .reader
                .query(|c| {
                    c.query_row(
                        "SELECT generation_id FROM ret_generation_heads WHERE scope_key=?1",
                        [scope_key(scope)],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(unavailable)?;
            serde_json::from_value(json!(value)).map_err(persistence)?
        };
        let record = self.generation(id, scope)?;
        if record.state != GenerationState::Active {
            return Err(RetrievalError::Stale);
        }
        Ok(record)
    }
    /// Projection metadata only; Root must still gate the actual query and
    /// every returned source. No content or source permission is implied.
    pub fn has_vectors(&self, scope: &UseScope) -> Result<bool, RetrievalError> {
        let generation = self.active(scope)?.plan.generation;
        if let UseScope::RunOnly { run_id } = scope {
            return Ok(self
                .temporary
                .lock()
                .map_err(persistence)?
                .get(run_id)
                .is_some_and(|s| {
                    s.documents
                        .iter()
                        .any(|((id, _), d)| *id == generation && !d.vectors.is_empty())
                }));
        }
        self.reader
            .query(|c| {
                c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM ret_embeddings WHERE generation_id=?1)",
                    [generation.to_string()],
                    |r| r.get::<_, bool>(0),
                )
            })
            .map_err(persistence)
    }
    /// Count vectors in the specified active long-term generation. This is a
    /// receipt for projection metadata. Source access is checked by search.
    pub fn active_vector_count(&self, generation: RunId) -> Result<u64, RetrievalError> {
        let count = self
            .reader
            .query(|db| {
                db.query_row(
                    "SELECT (SELECT count(*) FROM ret_embeddings WHERE generation_id=h.generation_id)
                     FROM ret_generation_heads h WHERE h.scope_key=?1 AND h.generation_id=?2",
                    [scope_key(&UseScope::LongTerm), generation.to_string()],
                    |row| row.get::<_, i64>(0),
                )
            })
            .map_err(unavailable)?;
        u64::try_from(count).map_err(persistence)
    }
    fn query_live(&self, query: &SemanticQuery, generation: RunId) -> bool {
        let operation = query
            .operation_use_scope
            .as_ref()
            .unwrap_or(&query.query.use_scope);
        let narrows = |stored: &UseScope| {
            stored == operation
                || matches!(
                    (stored, operation),
                    (UseScope::LongTerm, UseScope::RunOnly { .. })
                )
        };
        narrows(&query.query.use_scope)
            && narrows(
                query
                    .input_use_scope
                    .as_ref()
                    .unwrap_or(&query.query.use_scope),
            )
            && (self.search_gate)(query)
            && self
                .active(&query.query.use_scope)
                .is_ok_and(|g| g.plan.generation == generation)
            && (query.ephemeral_query
                || self
                    .sources
                    .current(
                        &query.query_source.source,
                        query
                            .input_use_scope
                            .as_ref()
                            .unwrap_or(&query.query.use_scope),
                    )
                    .is_ok_and(|s| s.revision == query.query_source.source_revision))
    }
    /// Cache only replaceable derived vectors, never source permission or text.
    /// LIF/Core must call this hook on source/index restriction and profile lock.
    pub fn invalidate_vector_cache(&self) -> Result<(), RetrievalError> {
        self.vector_cache.lock().map_err(persistence)?.take();
        Ok(())
    }
    fn project_live(&self, project: Option<EntityId>, hint: Option<EntityId>) -> bool {
        let canonical = project.and_then(|id| {
            self.memory
                .resolve_entity(id)
                .ok()
                .filter(|e| e.entity.kind == EntityKind::Project)
                .map(|e| e.entity.id)
        });
        if project.is_some() && canonical.is_none() {
            return false;
        }
        hint.is_none_or(|id| {
            self.memory
                .resolve_entity(id)
                .is_ok_and(|e| Some(e.entity.id) == canonical)
        })
    }
    fn vector_source_readable(
        &self,
        reference: &EvidenceRef,
        scope: &UseScope,
        source_permits: &mut HashMap<(SourceRef, RevisionRef, bool), bool>,
    ) -> Result<bool, RetrievalError> {
        let EvidenceLocator::Text { unit, .. } = &reference.locator else {
            return Err(RetrievalError::Invalid);
        };
        let transcript = matches!(unit, DocumentUnit::TranscriptSegment { .. });
        let key = (
            reference.source.clone(),
            reference.source_revision.clone(),
            transcript,
        );
        Ok(*source_permits.entry(key).or_insert_with(|| {
            self.sources
                .current(&reference.source, scope)
                .is_ok_and(|record| {
                    let availability = if transcript {
                        record.availability.transcript
                    } else {
                        record.availability.excerpt
                    };
                    record.revision == reference.source_revision
                        && !matches!(availability, Availability::Unavailable { .. })
                })
        }))
    }
    pub fn search(
        &self,
        query: &SemanticQuery,
        provider: &dyn ModelProvider,
    ) -> Result<SemanticResult, RetrievalError> {
        query.query.validate()?;
        if query.limit == 0
            || query.limit > 100
            || query.processing_epochs.validate().is_err()
            || !(self.search_gate)(query)
        {
            return Err(RetrievalError::Unavailable);
        }
        let generation = self.active(&query.query.use_scope)?;
        let id = generation.plan.generation;
        if query.ephemeral_query {
            if query.operation_use_scope.as_ref() != Some(&query.query.use_scope)
                || query.input_use_scope.as_ref() != Some(&query.query.use_scope)
            {
                return Err(RetrievalError::Invalid);
            }
        } else {
            let input = self
                .sources
                .resolve(
                    &query.query_source,
                    query
                        .input_use_scope
                        .as_ref()
                        .unwrap_or(&query.query.use_scope),
                )
                .map_err(unavailable)?;
            if input.current_revision != query.query_source.source_revision
                || input.exact_text.as_deref() != Some(&query.query.text)
            {
                return Err(RetrievalError::Invalid);
            }
        }
        let job: JobId = query
            .query
            .query_id
            .as_uuid()
            .try_into()
            .map_err(|_| RetrievalError::Invalid)?;
        let embedded = embed(
            provider,
            EmbeddingContext {
                space: &generation.plan.space,
                job,
                reference: &query.query_source,
                scope: query
                    .operation_use_scope
                    .as_ref()
                    .unwrap_or(&query.query.use_scope),
                epochs: &query.processing_epochs,
                is_query: true,
            },
            &query.query.text,
            &|| self.query_live(query, id),
        )?;
        let mut vector = Zeroizing::new(vec![0f32; 512]);
        for (_, _, row) in &embedded {
            for (out, value) in vector.iter_mut().zip(&row.vector) {
                *out += *value / (embedded.len() as f32);
            }
        }
        let norm = vector
            .iter()
            .map(|v| (*v as f64).powi(2))
            .sum::<f64>()
            .sqrt();
        if norm < 1e-12 || !norm.is_finite() {
            return Err(RetrievalError::Invalid);
        }
        for value in vector.iter_mut() {
            *value /= norm as f32;
        }
        let project_ids = if let UseScope::RunOnly { run_id } = &query.query.use_scope {
            self.temporary
                .lock()
                .map_err(persistence)?
                .get(run_id)
                .ok_or(RetrievalError::Unavailable)?
                .documents
                .iter()
                .filter(|((g, _), _)| *g == id)
                .map(|(_, d)| d.document.project)
                .collect::<BTreeSet<_>>()
        } else {
            self.reader
                .query(|c| {
                    c.query_map(
                        "SELECT DISTINCT project_id FROM ret_embeddings WHERE generation_id=?1",
                        [id.to_string()],
                        |r| r.get::<_, Option<String>>(0),
                    )
                })
                .map_err(persistence)?
                .into_iter()
                .map(|p| {
                    p.map(|s| serde_json::from_value(json!(s)).map_err(persistence))
                        .transpose()
                })
                .collect::<Result<BTreeSet<Option<EntityId>>, _>>()?
        };
        let permitted_projects = project_ids
            .into_iter()
            .filter(|p| self.project_live(*p, query.query.project_hint))
            .collect::<BTreeSet<_>>();
        let sql_projects = serde_json::to_string(
            &permitted_projects
                .iter()
                .map(|p| p.map(|p| p.to_string()).unwrap_or_default())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let cap = (query.limit as usize * 4).max(1);
        #[derive(Clone)]
        struct RankedCandidate {
            meta: VectorMetadata,
            score: f64,
        }
        impl PartialEq for RankedCandidate {
            fn eq(&self, other: &Self) -> bool {
                self.score.to_bits() == other.score.to_bits()
                    && self.meta.document_key == other.meta.document_key
            }
        }
        impl Eq for RankedCandidate {}
        impl PartialOrd for RankedCandidate {
            fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(other))
            }
        }
        impl Ord for RankedCandidate {
            fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                // Max-heap keeps the *worst* candidate at `.peek()`:
                // lower score is "greater" (evicted first); on ties, larger document_key is "greater".
                other
                    .score
                    .total_cmp(&self.score)
                    .then_with(|| self.meta.document_key.cmp(&other.meta.document_key))
            }
        }
        let mut heap: std::collections::BinaryHeap<RankedCandidate> =
            std::collections::BinaryHeap::with_capacity(cap + 1);
        let mut compared = 0u64;
        let mut seen = HashSet::new();
        // Cache only within this admitted query, only source metadata (not its
        // text). The Root gate must bind current POL/deletion generations; any
        // restriction invalidates the entire query before another comparison.
        let mut source_permits = HashMap::new();
        if !(self.search_gate)(query) {
            return Err(RetrievalError::Stale);
        }
        let mut consider_score = |meta: &VectorMetadata, calc: &mut dyn FnMut() -> f64| -> Result<(), RetrievalError> {
            if (compared < 16 || compared & 255 == 0) && !(self.search_gate)(query) {
                return Err(RetrievalError::Stale);
            }
            if !permitted_projects.contains(&meta.project) {
                return Ok(());
            }
            if !self.vector_source_readable(
                &meta.reference,
                &query.query.use_scope,
                &mut source_permits,
            )? {
                return Ok(());
            }
            let score = calc().clamp(-1., 1.);
            compared += 1;
            if let Some(worst) = heap.peek()
                && heap.len() >= cap
                && other_is_better(worst.score, &worst.meta.document_key, score, &meta.document_key)
            {
                return Ok(());
            }
            if !seen.insert(meta.reference.clone()) {
                return Ok(());
            }
            heap.push(RankedCandidate {
                meta: meta.clone(),
                score,
            });
            if heap.len() > cap {
                heap.pop();
            }
            Ok(())
        };
        if let UseScope::RunOnly { run_id } = &query.query.use_scope {
            let rows = self
                .temporary
                .lock()
                .map_err(persistence)?
                .get(run_id)
                .ok_or(RetrievalError::Unavailable)?
                .documents
                .iter()
                .filter(|((g, _), _)| *g == id)
                .flat_map(|(_, d)| d.vectors.clone())
                .collect::<Vec<_>>();
            for row in &rows {
                let mut f = || dot_product(&vector, &row.vector);
                consider_score(&row.meta, &mut f)?;
            }
        } else if let Some(cache) = self.cached_vectors(query, id, &permitted_projects, &sql_projects)? {
            for (meta, row_vec) in cache.metas.iter().zip(cache.vectors.chunks_exact(512)) {
                let mut f = || dot_product_q15(&vector, row_vec);
                consider_score(meta, &mut f)?;
            }
        } else {
            let mut after = 0i64;
            let mut scratch = Zeroizing::new([0.0f32; 512]);
            loop {
                // Project metadata is selected before vector comparison. Alias
                // decisions are checked again by project_live and at handoff.
                let rows=self.reader.query(|c|c.query_map("SELECT row_id,metadata_json,vector FROM ret_embeddings INDEXED BY ret_embeddings_generation_row WHERE generation_id=?1 AND row_id>?2 AND COALESCE(project_id,'') IN (SELECT value FROM json_each(?3)) ORDER BY row_id LIMIT 512",rusqlite::params![id.to_string(),after,sql_projects],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,Vec<u8>>(2)?)))).map_err(persistence)?;
                if rows.is_empty() {
                    break;
                }
                for (row_id, metadata, bytes) in rows {
                    after = row_id;
                    let meta: VectorMetadata =
                        serde_json::from_str(&metadata).map_err(persistence)?;
                    // Avoid even decoding a vector outside the project scope.
                    if permitted_projects.contains(&meta.project) {
                        if bytes.len() != 2048 {
                            return Err(RetrievalError::Invalid);
                        }
                        for (dst, chunk) in scratch.iter_mut().zip(bytes.as_chunks::<4>().0) {
                            *dst = f32::from_le_bytes(*chunk);
                        }
                        if !valid_vector(&*scratch) {
                            return Err(RetrievalError::Invalid);
                        }
                        let mut f = || dot_product(&vector, &*scratch);
                        consider_score(&meta, &mut f)?;
                    }
                }
                if !self.query_live(query, id) {
                    return Err(RetrievalError::Stale);
                }
            }
        }
        let mut top: Vec<(VectorMetadata, f64)> = heap
            .into_iter()
            .map(|item| (item.meta, item.score))
            .collect();
        top.sort_by(|(a, x), (b, y)| {
            y.total_cmp(x)
                .then_with(|| a.document_key.cmp(&b.document_key))
        });
        let mut hits = vec![];
        let mut groups = BTreeSet::new();
        for (meta, score) in top {
            if !self.project_live(meta.project, query.query.project_hint) {
                return Err(RetrievalError::Stale);
            }
            let resolved = self
                .sources
                .resolve(&meta.reference, &query.query.use_scope)
                .map_err(unavailable)?;
            if resolved.current_revision != meta.reference.source_revision {
                return Err(RetrievalError::Stale);
            }
            let key = hash(&(&resolved.canonical_group, &meta.reference.locator))?;
            if groups.insert(key) {
                hits.push(SemanticHit {
                    document_key: meta.document_key,
                    reference: meta.reference,
                    project: meta.project,
                    exact_text: resolved.exact_text.ok_or(RetrievalError::Unavailable)?,
                    score,
                });
            }
            if hits.len() == query.limit as usize {
                break;
            }
        }
        if !self.query_live(query, id) {
            return Err(RetrievalError::Stale);
        }
        Ok(SemanticResult {
            generation: id,
            space: generation.plan.space,
            query_id: query.query.query_id,
            hits,
            compared_vectors: compared,
            gaps: if query.query.mode() == QueryMode::PeriodEnumeration {
                vec!["semantic_top_k_is_not_period_enumeration".into()]
            } else {
                vec![]
            },
        })
    }
    pub fn serialized_search(
        &self,
        query: &SemanticQuery,
        provider: &dyn ModelProvider,
    ) -> Result<Zeroizing<Vec<u8>>, RetrievalError> {
        let result = self.search(query, provider)?;
        let bytes = Zeroizing::new(serde_json::to_vec(&result).map_err(persistence)?);
        if !self.query_live(query, result.generation)
            || result.hits.iter().any(|h| {
                !self.project_live(h.project, query.query.project_hint)
                    || !self
                        .sources
                        .resolve(&h.reference, &query.query.use_scope)
                        .is_ok_and(|r| r.current_revision == h.reference.source_revision)
            })
        {
            return Err(RetrievalError::Stale);
        }
        Ok(bytes)
    }
    pub fn end_run(&self, run: RunId) -> Result<(), RetrievalError> {
        let _edit = self.edits.lock().map_err(persistence)?;
        self.temporary.lock().map_err(persistence)?.remove(&run);
        Ok(())
    }
}

#[inline]
fn dot_product(a: &[f32], b: &[f32]) -> f64 {
    let mut s0 = 0.0_f64;
    let mut s1 = 0.0_f64;
    let mut s2 = 0.0_f64;
    let mut s3 = 0.0_f64;
    let mut s4 = 0.0_f64;
    let mut s5 = 0.0_f64;
    let mut s6 = 0.0_f64;
    let mut s7 = 0.0_f64;
    let ca = a.chunks_exact(8);
    let cb = b.chunks_exact(8);
    let ra = ca.remainder();
    let rb = cb.remainder();
    for (xa, xb) in ca.zip(cb) {
        s0 += xa[0] as f64 * xb[0] as f64;
        s1 += xa[1] as f64 * xb[1] as f64;
        s2 += xa[2] as f64 * xb[2] as f64;
        s3 += xa[3] as f64 * xb[3] as f64;
        s4 += xa[4] as f64 * xb[4] as f64;
        s5 += xa[5] as f64 * xb[5] as f64;
        s6 += xa[6] as f64 * xb[6] as f64;
        s7 += xa[7] as f64 * xb[7] as f64;
    }
    let mut tail = 0.0_f64;
    for (&x, &y) in ra.iter().zip(rb.iter()) {
        tail += x as f64 * y as f64;
    }
    ((s0 + s1) + (s2 + s3)) + ((s4 + s5) + (s6 + s7)) + tail
}

#[inline]
fn dot_product_q15(query: &[f32], row: &[i16]) -> f64 {
    let mut s0 = 0.0_f32;
    let mut s1 = 0.0_f32;
    let mut s2 = 0.0_f32;
    let mut s3 = 0.0_f32;
    let mut s4 = 0.0_f32;
    let mut s5 = 0.0_f32;
    let mut s6 = 0.0_f32;
    let mut s7 = 0.0_f32;
    let ca = query.chunks_exact(8);
    let cb = row.chunks_exact(8);
    let ra = ca.remainder();
    let rb = cb.remainder();
    for (xa, xb) in ca.zip(cb) {
        s0 += xa[0] * xb[0] as f32;
        s1 += xa[1] * xb[1] as f32;
        s2 += xa[2] * xb[2] as f32;
        s3 += xa[3] * xb[3] as f32;
        s4 += xa[4] * xb[4] as f32;
        s5 += xa[5] * xb[5] as f32;
        s6 += xa[6] * xb[6] as f32;
        s7 += xa[7] * xb[7] as f32;
    }
    let mut tail = 0.0_f32;
    for (&x, &y) in ra.iter().zip(rb.iter()) {
        tail += x * y as f32;
    }
    ((((s0 + s1) + (s2 + s3)) + ((s4 + s5) + (s6 + s7)) + tail) as f64) * Q15_INV_SCALE
}

#[inline]
fn other_is_better(best_worst_score: f64, best_worst_key: &str, score: f64, key: &str) -> bool {
    best_worst_score
        .total_cmp(&score)
        .then_with(|| key.cmp(best_worst_key))
        .is_gt()
}

#[cfg(test)]
mod semantic_unit_tests {
    use super::*;

    #[test]
    fn q15_vector_cache_matches_f32_dot_product_within_1e_4() {
        let mut v1 = [0.0f32; 512];
        let mut v2 = [0.0f32; 512];
        for i in 0..512 {
            v1[i] = ((i as f32 * 0.13).sin()) + 0.1;
            v2[i] = ((i as f32 * 0.29).cos()) - 0.05;
        }
        let n1 = v1.iter().map(|x| x * x).sum::<f32>().sqrt();
        let n2 = v2.iter().map(|x| x * x).sum::<f32>().sqrt();
        for x in &mut v1 { *x /= n1; }
        for x in &mut v2 { *x /= n2; }
        let bytes = encode_vector(&v2);
        let mut q15 = Vec::new();
        decode_vector_q15_into(&bytes, &mut q15).unwrap();
        let exact = dot_product(&v1, &v2);
        let approx = dot_product_q15(&v1, &q15);
        assert!((exact - approx).abs() < 1e-4, "exact={exact}, approx={approx}");
    }

    #[test]
    fn smart_text_chunks_splits_dense_ascii_and_respects_boundaries() {
        let dense = "https://example.com/api/v1/fancy_zones/zone_set/".repeat(25);
        let chunks = smart_text_chunks(&dense, 480, 440).unwrap();
        assert!(chunks.len() >= 2);
        for (_, _, text) in &chunks {
            assert!(estimated_bge_tokens(text) <= 442);
        }
    }
}
