//! Source-grounded, replaceable fulltext projections. Raw source text stays ING.
use crate::*;
use crate::{access_filter::*, tokenizer::*};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::EntityKind;
use memoweave_memory::MemoryRepository;
use memoweave_policy::UseScope;
use memoweave_storage::{
    CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView, StorageError,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
use zeroize::{Zeroize, Zeroizing};
#[path = "fulltext_lifecycle.rs"]
mod lifecycle;

pub fn migration() -> Migration {
    Migration {
        owner: "RET",
        version: 1,
        tables: &[
            "ret_search_documents",
            "ret_fulltext",
            "ret_exact_terms",
            "ret_index_operations",
        ],
        sql: include_str!("../migrations/001_fulltext.sql"),
    }
}
/// Preserve prior migration checksums when upgrading existing profiles.
pub fn exact_term_document_migration() -> Migration {
    Migration {
        owner: "RET",
        version: 4,
        tables: &[],
        sql: "CREATE INDEX ret_terms_document ON ret_exact_terms(document_key);",
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexRequest {
    pub operation: RunId,
    pub document_key: String,
    pub reference: EvidenceRef,
    pub project: Option<EntityId>,
    pub catalog_ids: Vec<EntityId>,
    pub use_scope: UseScope,
    pub processing_epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchDocument {
    pub document_key: String,
    pub revision: RevisionRef,
    pub reference: EvidenceRef,
    pub project: Option<EntityId>,
    pub tokenizer: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tokens: Vec<TextToken>,
    pub use_scope: UseScope,
    pub input_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    screen_text_sha256: Option<[u8; 32]>,
}
#[derive(Serialize)]
struct PersistedSearchDocument<'a> {
    document_key: &'a str,
    revision: &'a RevisionRef,
    reference: &'a EvidenceRef,
    project: Option<EntityId>,
    tokenizer: &'a str,
    use_scope: &'a UseScope,
    input_hash: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    screen_text_sha256: Option<[u8; 32]>,
}
impl SearchDocument {
    fn persisted_json(&self) -> String {
        serde_json::to_string(&PersistedSearchDocument {
            document_key: &self.document_key,
            revision: &self.revision,
            reference: &self.reference,
            project: self.project,
            tokenizer: &self.tokenizer,
            use_scope: &self.use_scope,
            input_hash: &self.input_hash,
            screen_text_sha256: self.screen_text_sha256,
        })
        .unwrap()
    }
}
impl Drop for SearchDocument {
    fn drop(&mut self) {
        for t in &mut self.tokens {
            t.term.zeroize();
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FulltextQuery {
    pub query: QuerySpec,
    pub processing_epochs: Epochs,
    pub limit: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FulltextHit {
    pub document_key: String,
    pub reference: EvidenceRef,
    pub exact_text: String,
    pub project: Option<EntityId>,
    pub rank: f64,
}
impl Drop for FulltextHit {
    fn drop(&mut self) {
        self.exact_text.zeroize();
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FulltextResult {
    pub query_id: RunId,
    pub query_revision: u32,
    pub hits: Vec<FulltextHit>,
    pub gaps: Vec<String>,
    pub use_scope: UseScope,
    pub processing_epochs: Epochs,
}
type TemporaryIndexOperations = BTreeMap<RunId, BTreeMap<RunId, (String, RevisionRef)>>;
pub struct FulltextIndex {
    writer: ModuleWriter,
    reader: ReadView,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    index_gate: IndexGate,
    search_gate: SearchGate,
    edits: Mutex<()>,
    temporary: Mutex<BTreeMap<RunId, BTreeMap<String, SearchDocument>>>,
    temporary_operations: Mutex<TemporaryIndexOperations>,
}
impl FulltextIndex {
    /// Uses only the injected authoritative source resolver; caller supplies no
    /// representation. The guard is local to one synchronous indexing operation.
    pub fn source_read_snapshot(
        &self,
        source: &SourceRef,
        revision: &RevisionRef,
        scope: &UseScope,
    ) -> Result<Box<dyn memoweave_ingestion::EvidenceReadSnapshot + '_>, RetrievalError> {
        self.sources
            .read_snapshot(source, revision, scope)
            .map_err(|_| RetrievalError::Unavailable)
    }
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        index_gate: IndexGate,
        search_gate: SearchGate,
    ) -> Self {
        Self {
            writer,
            reader,
            sources,
            memory,
            index_gate,
            search_gate,
            edits: Mutex::new(()),
            temporary: Mutex::new(BTreeMap::new()),
            temporary_operations: Mutex::new(BTreeMap::new()),
        }
    }
    fn index_live(&self, request: &IndexRequest) -> bool {
        (self.index_gate)(request)
            && scope_live(&request.reference, &request.use_scope, &self.sources)
    }
    fn load_document(
        &self,
        key: &str,
        scope: &UseScope,
    ) -> Result<Option<SearchDocument>, RetrievalError> {
        if let UseScope::RunOnly { run_id } = scope {
            return Ok(self
                .temporary
                .lock()
                .map_err(|_| RetrievalError::Persistence)?
                .get(run_id)
                .and_then(|s| s.get(key))
                .cloned());
        }
        match self.reader.query(|c| {
            c.query_row(
                "SELECT document_json FROM ret_search_documents WHERE document_key=?1",
                [key],
                |r| r.get::<_, String>(0),
            )
        }) {
            Ok(raw) => serde_json::from_str(&raw)
                .map(Some)
                .map_err(|_| RetrievalError::Persistence),
            Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => Ok(None),
            Err(_) => Err(RetrievalError::Persistence),
        }
    }
    pub fn upsert(&self, request: IndexRequest) -> Result<RevisionRef, RetrievalError> {
        static TRACE_ROW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let trace = (std::env::var("MEMOWEAVE_IMPORT_TRACE").as_deref() == Ok("1")
            && TRACE_ROW.fetch_add(1, std::sync::atomic::Ordering::Relaxed).is_multiple_of(128))
            .then(std::time::Instant::now);
        let mark = |phase: &str| { if let Some(at) = trace { eprintln!("ret_upsert_stage phase={phase} elapsed_us={}", at.elapsed().as_micros()); } };
        if request.document_key.is_empty()
            || request.document_key.len() > 512
            || request.catalog_ids.len() > 512
            || request.processing_epochs.validate().is_err()
            || !self.index_live(&request)
        {
            return Err(RetrievalError::Unavailable);
        }
        let _edit = self.edits.lock().map_err(|_| RetrievalError::Persistence)?;
        mark("gate_done");
        let request_hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&request).map_err(|_| RetrievalError::Invalid)?)
        );
        let replay = if let UseScope::RunOnly { run_id } = &request.use_scope {
            self.temporary_operations
                .lock()
                .map_err(|_| RetrievalError::Persistence)?
                .get(run_id)
                .and_then(|ops| ops.get(&request.operation))
                .cloned()
        } else {
            match self.reader.query(|c| c.query_row(
                "SELECT request_hash,receipt_json FROM ret_index_operations WHERE operation_id=?1",
                [request.operation.to_string()], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))
            )) {
                Ok((hash, raw)) => Some((hash, serde_json::from_str(&raw).map_err(|_| RetrievalError::Persistence)?)),
                Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => None,
                Err(_) => return Err(RetrievalError::Persistence),
            }
        };
        if let Some((hash, revision)) = replay {
            if hash != request_hash {
                return Err(RetrievalError::Stale);
            }
            if !self.index_live(&request)
                || self
                    .load_document(&request.document_key, &request.use_scope)?
                    .is_none_or(|doc| doc.revision != revision)
            {
                return Err(RetrievalError::Stale);
            }
            return Ok(revision);
        }
        let resolved = self
            .sources
            .resolve(&request.reference, &request.use_scope)
            .map_err(|_| RetrievalError::Unavailable)?;
        let text = resolved.exact_text.ok_or(RetrievalError::Invalid)?;
        let screen_text_sha256 = (resolved.source_kind == SourceKind::Screen)
            .then(|| Sha256::digest(text.as_bytes()).into());
        mark("resolve_done");
        let mut aliases = vec![];
        let mut catalogs = vec![];
        for id in &request.catalog_ids {
            let e = self
                .memory
                .resolve_entity(*id)
                .map_err(|_| RetrievalError::Unavailable)?;
            for n in std::iter::once(&e.entity.name).chain(&e.entity.aliases) {
                if !n.is_empty() && n.chars().count() <= 64 && !aliases.contains(n) {
                    aliases.push(n.clone());
                }
            }
            catalogs.push(e.revision);
        }
        if request.project.is_some_and(|id| {
            !self
                .memory
                .resolve_entity(id)
                .is_ok_and(|e| e.entity.kind == EntityKind::Project)
        }) {
            return Err(RetrievalError::Unavailable);
        }
        let tokens = tokenize(&text, &aliases)?;
        let label_terms: Vec<String> = self
            .sources
            .current(&request.reference.source, &request.use_scope)
            .ok()
            .and_then(|r| tokenize(&r.display_name, &[]).ok())
            .into_iter()
            .flatten()
            .filter(|t| t.kind != TokenKind::ShortFallback)
            .map(|t| fts_term(&t.term))
            .collect();
        let input_hash = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(
                    TOKENIZER_ID,
                    &request.reference,
                    request.project,
                    &tokens,
                    &request.use_scope
                ))
                .map_err(|_| RetrievalError::Invalid)?
            )
        );
        let previous = self.load_document(&request.document_key, &request.use_scope)?;
        mark("prepare_done");
        if let Some(previous) = &previous
            && previous.reference.source != request.reference.source
        {
            return Err(RetrievalError::Invalid);
        }
        let revision = RevisionRef {
            entity_id: previous
                .as_ref()
                .map_or_else(EntityId::new, |d| d.revision.entity_id),
            revision_id: RevisionId::new(),
            number: previous
                .as_ref()
                .map_or(1, |d| d.revision.number.saturating_add(1)),
        };
        if revision.number > MAX_WIRE_INTEGER {
            return Err(RetrievalError::Invalid);
        }
        let document = SearchDocument {
            document_key: request.document_key.clone(),
            revision: revision.clone(),
            reference: request.reference.clone(),
            project: request.project,
            tokenizer: TOKENIZER_ID.into(),
            tokens,
            use_scope: request.use_scope.clone(),
            input_hash,
            screen_text_sha256,
        };
        let live = || {
            self.index_live(&request)
                && catalogs.iter().all(|r| {
                    self.memory
                        .resolve_entity(r.entity_id)
                        .is_ok_and(|e| e.revision == *r)
                })
        };
        if let UseScope::RunOnly { run_id } = &request.use_scope {
            if !live() {
                return Err(RetrievalError::Unavailable);
            }
            let mut state = self
                .temporary
                .lock()
                .map_err(|_| RetrievalError::Persistence)?;
            let docs = state.entry(*run_id).or_default();
            let mut operations = self
                .temporary_operations
                .lock()
                .map_err(|_| RetrievalError::Persistence)?;
            let ops = operations.entry(*run_id).or_default();
            if docs.len() >= 4096 && !docs.contains_key(&request.document_key) || ops.len() >= 8192
            {
                return Err(RetrievalError::Invalid);
            }
            docs.insert(request.document_key, document);
            ops.insert(request.operation, (request_hash, revision.clone()));
            return Ok(revision);
        }
        let spec = CommandSpec {
            idempotency_key: format!("ret:index:{}", request.operation),
            input_hash: request_hash,
            epochs: request.processing_epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("document:{}", revision.entity_id),
                expected_revision: revision.number - 1,
            }],
        };
        let receipt = self.writer.command(&spec,||if live(){Ok(())}else{Err(StorageError::Rejected("index_input_unavailable".into()))},|tx|{
            let prior=tx.query_map("SELECT rowid FROM ret_search_documents WHERE document_key=?1",[&request.document_key],|r|r.get::<_,i64>(0))?;
            if let Some(rowid)=prior.first(){tx.execute("DELETE FROM ret_fulltext WHERE rowid=?1",[rowid])?;}
            tx.execute("DELETE FROM ret_exact_terms WHERE document_key=?1",[&request.document_key])?;
            tx.execute("INSERT INTO ret_search_documents(document_key,source_key,project_key,document_json) VALUES(?1,?2,?3,?4) ON CONFLICT(document_key) DO UPDATE SET source_key=excluded.source_key,project_key=excluded.project_key,document_json=excluded.document_json",rusqlite::params![request.document_key,request.reference.source.idempotency_key(),request.project.map(|id| id.to_string()).unwrap_or_default(),document.persisted_json()])?;
            let rowid=tx.query_row("SELECT rowid FROM ret_search_documents WHERE document_key=?1",[&request.document_key],|r|r.get::<_,i64>(0))?;
            let mut fts_terms: Vec<String> = document
                .tokens
                .iter()
                .filter(|t| t.kind != TokenKind::ShortFallback)
                .map(|t| fts_term(&t.term))
                .collect();
            fts_terms.extend(label_terms.iter().cloned());
            let stream = fts_terms.join(" ");
            tx.execute("INSERT INTO ret_fulltext(rowid,tokens) VALUES(?1,?2)",rusqlite::params![rowid,stream])?;
            for token in &document.tokens{if matches!(token.kind,TokenKind::EntityAlias|TokenKind::ShortFallback){tx.execute("INSERT INTO ret_exact_terms VALUES(?1,?2,?3,?4,?5)",rusqlite::params![request.document_key,token.term,token.start_char,token.end_char,if token.kind==TokenKind::EntityAlias{"alias"}else{"short"}])?;}}
            tx.execute("INSERT INTO ret_index_operations VALUES(?1,?2,?3)",rusqlite::params![request.operation.to_string(),spec.input_hash,serde_json::to_string(&revision).unwrap()])?;
            tx.emit("search.document.changed",json!({"document_key":request.document_key,"revision":revision}))?;Ok(json!({"revision":revision}))
        }).map_err(|e|match e{StorageError::Conflict=>RetrievalError::Stale,StorageError::Rejected(_)=>RetrievalError::Unavailable,_=>RetrievalError::Persistence})?;
        mark("write_done");
        if receipt.replayed {
            serde_json::from_value(receipt.result["revision"].clone())
                .map_err(|_| RetrievalError::Persistence)
        } else {
            Ok(revision)
        }
    }

    pub fn upsert_batch(&self, requests: Vec<IndexRequest>) -> Result<Vec<RevisionRef>, RetrievalError> {
        if requests.is_empty() {
            return Ok(vec![]);
        }
        if requests.len() == 1
            || requests
                .iter()
                .any(|r| matches!(r.use_scope, UseScope::RunOnly { .. }))
        {
            return requests.into_iter().map(|r| self.upsert(r)).collect();
        }
        let shared_epochs = &requests[0].processing_epochs;
        if requests
            .iter()
            .any(|r| r.processing_epochs != *shared_epochs)
        {
            return requests.into_iter().map(|r| self.upsert(r)).collect();
        }
        let mut seen_keys = std::collections::HashSet::with_capacity(requests.len());
        for r in &requests {
            if r.document_key.is_empty()
                || r.document_key.len() > 512
                || r.catalog_ids.len() > 512
                || r.processing_epochs.validate().is_err()
                || !self.index_live(r)
            {
                return Err(RetrievalError::Unavailable);
            }
            if !seen_keys.insert(r.document_key.as_str()) {
                return requests.into_iter().map(|req| self.upsert(req)).collect();
            }
        }
        let _edit = self.edits.lock().map_err(|_| RetrievalError::Persistence)?;
        struct PreparedItem {
            request: IndexRequest,
            request_hash: String,
            catalogs: Vec<RevisionRef>,
            document: SearchDocument,
            label_terms: Vec<String>,
            revision: RevisionRef,
            expected_revision: u64,
        }
        let mut results: Vec<Option<RevisionRef>> = vec![None; requests.len()];
        let mut pending: Vec<(usize, PreparedItem)> = Vec::new();
        for (idx, request) in requests.into_iter().enumerate() {
            let request_hash = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&request).map_err(|_| RetrievalError::Invalid)?)
            );
            let replay = match self.reader.query(|c| {
                c.query_row(
                    "SELECT request_hash,receipt_json FROM ret_index_operations WHERE operation_id=?1",
                    [request.operation.to_string()],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            }) {
                Ok((hash, raw)) => Some((
                    hash,
                    serde_json::from_str::<RevisionRef>(&raw)
                        .map_err(|_| RetrievalError::Persistence)?,
                )),
                Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => None,
                Err(_) => return Err(RetrievalError::Persistence),
            };
            if let Some((hash, revision)) = replay {
                if hash != request_hash
                    || !self.index_live(&request)
                    || self
                        .load_document(&request.document_key, &request.use_scope)?
                        .is_none_or(|doc| doc.revision != revision)
                {
                    return Err(RetrievalError::Stale);
                }
                results[idx] = Some(revision);
                continue;
            }
            let resolved = self
                .sources
                .resolve(&request.reference, &request.use_scope)
                .map_err(|_| RetrievalError::Unavailable)?;
            let text = resolved.exact_text.ok_or(RetrievalError::Invalid)?;
            let screen_text_sha256 = (resolved.source_kind == SourceKind::Screen)
                .then(|| Sha256::digest(text.as_bytes()).into());
            let mut aliases = vec![];
            let mut catalogs = vec![];
            for id in &request.catalog_ids {
                let e = self
                    .memory
                    .resolve_entity(*id)
                    .map_err(|_| RetrievalError::Unavailable)?;
                for n in std::iter::once(&e.entity.name).chain(&e.entity.aliases) {
                    if !n.is_empty() && n.chars().count() <= 64 && !aliases.contains(n) {
                        aliases.push(n.clone());
                    }
                }
                catalogs.push(e.revision);
            }
            if request.project.is_some_and(|id| {
                !self
                    .memory
                    .resolve_entity(id)
                    .is_ok_and(|e| e.entity.kind == EntityKind::Project)
            }) {
                return Err(RetrievalError::Unavailable);
            }
            let tokens = tokenize(&text, &aliases)?;
            let label_terms: Vec<String> = self
                .sources
                .current(&request.reference.source, &request.use_scope)
                .ok()
                .and_then(|r| tokenize(&r.display_name, &[]).ok())
                .into_iter()
                .flatten()
                .filter(|t| t.kind != TokenKind::ShortFallback)
                .map(|t| fts_term(&t.term))
                .collect();
            let input_hash = format!(
                "{:x}",
                Sha256::digest(
                    serde_json::to_vec(&(
                        TOKENIZER_ID,
                        &request.reference,
                        request.project,
                        &tokens,
                        &request.use_scope
                    ))
                    .map_err(|_| RetrievalError::Invalid)?
                )
            );
            let previous = self.load_document(&request.document_key, &request.use_scope)?;
            if let Some(previous) = &previous
                && previous.reference.source != request.reference.source
            {
                return Err(RetrievalError::Invalid);
            }
            let revision = RevisionRef {
                entity_id: previous
                    .as_ref()
                    .map_or_else(EntityId::new, |d| d.revision.entity_id),
                revision_id: RevisionId::new(),
                number: previous
                    .as_ref()
                    .map_or(1, |d| d.revision.number.saturating_add(1)),
            };
            if revision.number > MAX_WIRE_INTEGER {
                return Err(RetrievalError::Invalid);
            }
            let document = SearchDocument {
                document_key: request.document_key.clone(),
                revision: revision.clone(),
                reference: request.reference.clone(),
                project: request.project,
                tokenizer: TOKENIZER_ID.into(),
                tokens,
                use_scope: request.use_scope.clone(),
                input_hash,
                screen_text_sha256,
            };
            pending.push((
                idx,
                PreparedItem {
                    request,
                    request_hash,
                    catalogs,
                    document,
                    label_terms,
                    expected_revision: revision.number - 1,
                    revision,
                },
            ));
        }
        if pending.is_empty() {
            return Ok(results.into_iter().map(|r| r.unwrap()).collect());
        }
        let mut op_hasher = Sha256::new();
        let mut input_hasher = Sha256::new();
        let mut cas = Vec::with_capacity(pending.len());
        for (_, item) in &pending {
            op_hasher.update(item.request.operation.to_string().as_bytes());
            input_hasher.update(item.request_hash.as_bytes());
            cas.push(CompareAndSwap {
                entity_key: format!("document:{}", item.revision.entity_id),
                expected_revision: item.expected_revision,
            });
        }
        let batch_epochs = pending[0].1.request.processing_epochs.clone();
        let spec = CommandSpec {
            idempotency_key: format!("ret:index-batch:{:x}", op_hasher.finalize()),
            input_hash: format!("{:x}", input_hasher.finalize()),
            epochs: batch_epochs,
            compare_and_swap: cas,
        };
        let live = || {
            pending.iter().all(|(_, item)| {
                self.index_live(&item.request)
                    && item.catalogs.iter().all(|r| {
                        self.memory
                            .resolve_entity(r.entity_id)
                            .is_ok_and(|e| e.revision == *r)
                    })
            })
        };
        let receipt = self
            .writer
            .command(
                &spec,
                || {
                    if live() {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("index_input_unavailable".into()))
                    }
                },
                |tx| {
                    let mut revisions = Vec::with_capacity(pending.len());
                    for (_, item) in &pending {
                        let key = &item.request.document_key;
                        let prior = tx.query_map(
                            "SELECT rowid FROM ret_search_documents WHERE document_key=?1",
                            [key],
                            |r| r.get::<_, i64>(0),
                        )?;
                        if let Some(rowid) = prior.first() {
                            tx.execute("DELETE FROM ret_fulltext WHERE rowid=?1", [rowid])?;
                        }
                        tx.execute("DELETE FROM ret_exact_terms WHERE document_key=?1", [key])?;
                        tx.execute(
                            "INSERT INTO ret_search_documents(document_key,source_key,project_key,document_json) VALUES(?1,?2,?3,?4) ON CONFLICT(document_key) DO UPDATE SET source_key=excluded.source_key,project_key=excluded.project_key,document_json=excluded.document_json",
                            rusqlite::params![
                                key,
                                item.request.reference.source.idempotency_key(),
                                item.request.project.map(|id| id.to_string()).unwrap_or_default(),
                                item.document.persisted_json()
                            ],
                        )?;
                        let rowid = tx.query_row(
                            "SELECT rowid FROM ret_search_documents WHERE document_key=?1",
                            [key],
                            |r| r.get::<_, i64>(0),
                        )?;
                        let mut fts_terms: Vec<String> = item
                            .document
                            .tokens
                            .iter()
                            .filter(|t| t.kind != TokenKind::ShortFallback)
                            .map(|t| fts_term(&t.term))
                            .collect();
                        fts_terms.extend(item.label_terms.iter().cloned());
                        let stream = fts_terms.join(" ");
                        tx.execute(
                            "INSERT INTO ret_fulltext(rowid,tokens) VALUES(?1,?2)",
                            rusqlite::params![rowid, stream],
                        )?;
                        for token in &item.document.tokens {
                            if matches!(token.kind, TokenKind::EntityAlias | TokenKind::ShortFallback) {
                                tx.execute(
                                    "INSERT INTO ret_exact_terms VALUES(?1,?2,?3,?4,?5)",
                                    rusqlite::params![
                                        key,
                                        token.term,
                                        token.start_char,
                                        token.end_char,
                                        if token.kind == TokenKind::EntityAlias {
                                            "alias"
                                        } else {
                                            "short"
                                        }
                                    ],
                                )?;
                            }
                        }
                        tx.execute(
                            "INSERT INTO ret_index_operations VALUES(?1,?2,?3)",
                            rusqlite::params![
                                item.request.operation.to_string(),
                                item.request_hash,
                                serde_json::to_string(&item.revision).unwrap()
                            ],
                        )?;
                        tx.emit(
                            "search.document.changed",
                            json!({"document_key": key, "revision": item.revision}),
                        )?;
                        revisions.push(item.revision.clone());
                    }
                    Ok(json!({"revisions": revisions}))
                },
            )
            .map_err(|e| match e {
                StorageError::Conflict => RetrievalError::Stale,
                StorageError::Rejected(_) => RetrievalError::Unavailable,
                _ => RetrievalError::Persistence,
            })?;
        let written: Vec<RevisionRef> = if receipt.replayed {
            serde_json::from_value(receipt.result["revisions"].clone())
                .map_err(|_| RetrievalError::Persistence)?
        } else {
            pending.into_iter().map(|(_, item)| item.revision).collect()
        };
        let mut iter = written.into_iter();
        for slot in &mut results {
            if slot.is_none() {
                *slot = iter.next();
            }
        }
        Ok(results.into_iter().map(|r| r.unwrap()).collect())
    }
    fn query_live(&self, request: &FulltextQuery) -> bool {
        (self.search_gate)(request)
            && request.processing_epochs.validate().is_ok()
            && request.query.project_hint.is_none_or(|id| {
                self.memory
                    .resolve_entity(id)
                    .is_ok_and(|e| e.entity.kind == EntityKind::Project)
            })
    }
    pub fn search(&self, request: &FulltextQuery) -> Result<FulltextResult, RetrievalError> {
        self.search_in(request, None)
    }

    pub(crate) fn search_in_occurrence_sources(
        &self,
        request: &FulltextQuery,
        sources: &[SourceRef],
    ) -> Result<FulltextResult, RetrievalError> {
        if sources.is_empty() || sources.len() > 256 || request.query.use_scope != UseScope::LongTerm {
            return Err(RetrievalError::Invalid);
        }
        let keys: Vec<_> = sources.iter().map(SourceRef::idempotency_key).collect();
        self.search_in(request, Some(&keys))
    }

    fn search_in(&self, request: &FulltextQuery, source_keys: Option<&[String]>) -> Result<FulltextResult, RetrievalError> {
        request.query.validate()?;
        if request.limit == 0 || request.limit > 100 || !self.query_live(request) {
            return Err(RetrievalError::Unavailable);
        }
        let qtokens = tokenize(&request.query.text, &[])?;
        let informative_terms = query_informative_terms(&request.query.text);
        let (strict_and, or_expr) =
            query_fts_expressions_for_text(&request.query.text, &qtokens);
        let expression = &or_expr;
        let literal = normalized(request.query.text.trim());
        let short = literal.chars().count() <= 2;
        let mut gaps = vec![];
        let mut candidates = BTreeMap::<String, (SearchDocument, f64, Option<(u32, u32)>)>::new();
        let mut display_name_matched = std::collections::HashSet::<String>::new();
        let mut occurrence_only = false;
        if let UseScope::RunOnly { run_id } = &request.query.use_scope {
            let docs = self
                .temporary
                .lock()
                .map_err(|_| RetrievalError::Persistence)?
                .get(run_id)
                .map_or(vec![], |s| s.values().cloned().collect::<Vec<_>>());
            for doc in docs {
                let exact = doc.tokens.iter().any(|t| {
                    t.term == literal
                        && (t.kind == TokenKind::EntityAlias
                            || request.query.project_hint.is_some())
                });
                let n = doc
                    .tokens
                    .iter()
                    .filter(|t| {
                        qtokens
                            .iter()
                            .any(|q| q.term == t.term && q.kind != TokenKind::ShortFallback)
                    })
                    .count();
                if n > 0 || exact {
                    let rank = if exact { -100.0 } else { -(n as f64) };
                    candidates.insert(doc.document_key.clone(), (doc, rank, None));
                }
            }
        } else {
            // Resolve the current catalog before applying the candidate budget. A busy
            // project must not crowd a different project's hits out of the first page.
            let project_keys = if let Some(hint) = request.query.project_hint {
                let target = self
                    .memory
                    .resolve_entity(hint)
                    .map_err(|_| RetrievalError::Unavailable)?
                    .entity
                    .id;
                let keys = self
                    .reader
                    .query(|c| {
                        c.query_map(
                            "SELECT DISTINCT project_key FROM ret_search_documents",
                            [],
                            |r| r.get::<_, String>(0),
                        )
                    })
                    .map_err(|_| RetrievalError::Persistence)?;
                Some(
                    keys.into_iter()
                        .filter(|key| {
                            serde_json::from_value::<EntityId>(serde_json::Value::String(
                                key.clone(),
                            ))
                            .ok()
                            .and_then(|id| self.memory.resolve_entity(id).ok())
                            .is_some_and(|entry| entry.entity.id == target)
                        })
                        .collect::<Vec<_>>(),
                )
            } else {
                None
            };
            let projects_json =
                serde_json::to_string(&project_keys).map_err(|_| RetrievalError::Invalid)?;
            let sources_json = serde_json::to_string(&source_keys).map_err(|_| RetrievalError::Invalid)?;
            if !expression.is_empty() {
                if let Some(and_expr) = &strict_and {
                    let rows=self.reader.query(|c|c.query_map("SELECT d.document_json,bm25(ret_fulltext) FROM ret_fulltext JOIN ret_search_documents d ON d.rowid=ret_fulltext.rowid WHERE ret_fulltext MATCH ?1 AND (?2='null' OR d.project_key IN (SELECT value FROM json_each(?2))) AND (?3='null' OR d.source_key IN (SELECT value FROM json_each(?3))) ORDER BY bm25(ret_fulltext),d.document_key LIMIT 500",rusqlite::params![and_expr,projects_json,sources_json],|r|Ok((r.get::<_,String>(0)?,r.get::<_,f64>(1)?)))).map_err(|_|RetrievalError::Persistence)?;
                    if rows.len() == 500 {
                        gaps.push("fulltext_candidate_budget_reached".into());
                    }
                    for (raw, rank) in rows {
                        let doc: SearchDocument =
                            serde_json::from_str(&raw).map_err(|_| RetrievalError::Persistence)?;
                        candidates
                            .entry(doc.document_key.clone())
                            .or_insert((doc, rank - 10.0, None));
                    }
                }
                if strict_and.is_none() || candidates.len() < (request.limit as usize).max(16) {
                    let rows=self.reader.query(|c|c.query_map("SELECT d.document_json,bm25(ret_fulltext) FROM ret_fulltext JOIN ret_search_documents d ON d.rowid=ret_fulltext.rowid WHERE ret_fulltext MATCH ?1 AND (?2='null' OR d.project_key IN (SELECT value FROM json_each(?2))) AND (?3='null' OR d.source_key IN (SELECT value FROM json_each(?3))) ORDER BY bm25(ret_fulltext),d.document_key LIMIT 500",rusqlite::params![or_expr,projects_json,sources_json],|r|Ok((r.get::<_,String>(0)?,r.get::<_,f64>(1)?)))).map_err(|_|RetrievalError::Persistence)?;
                    if rows.len() == 500
                        && !gaps.iter().any(|g| g == "fulltext_candidate_budget_reached")
                    {
                        gaps.push("fulltext_candidate_budget_reached".into());
                    }
                    for (raw, rank) in rows {
                        let doc: SearchDocument =
                            serde_json::from_str(&raw).map_err(|_| RetrievalError::Persistence)?;
                        candidates
                            .entry(doc.document_key.clone())
                            .or_insert((doc, rank, None));
                    }
                }
            }
            if short {
                let rows=self.reader.query(|c|c.query_map("SELECT d.document_json,MIN(t.start_char),MIN(t.end_char) FROM ret_exact_terms t JOIN ret_search_documents d ON d.document_key=t.document_key WHERE t.term=?1 AND (t.kind='alias' OR ?2=1) AND (?3='null' OR d.project_key IN (SELECT value FROM json_each(?3))) AND (?4='null' OR d.source_key IN (SELECT value FROM json_each(?4))) GROUP BY d.document_key ORDER BY d.document_key LIMIT 200",rusqlite::params![literal,i32::from(request.query.project_hint.is_some()),projects_json,sources_json],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u32>(1)?,r.get::<_,u32>(2)?)))).map_err(|_|RetrievalError::Persistence)?;
                if rows.len() == 200 {
                    gaps.push("exact_term_candidate_budget_reached".into());
                }
                for (raw, start_c, end_c) in rows {
                    let doc: SearchDocument =
                        serde_json::from_str(&raw).map_err(|_| RetrievalError::Persistence)?;
                    candidates.insert(doc.document_key.clone(), (doc, -100.0, Some((start_c, end_c))));
                }
            }
            if request.query.use_scope == UseScope::LongTerm && source_keys.is_none() && !informative_terms.is_empty() {
                if let Ok(name_hits) = self.sources.display_name_candidates(&informative_terms, 64) {
                    for (source, matched_count) in name_hits {
                        let source_key = source.idempotency_key();
                        display_name_matched.insert(source_key.clone());
                        let doc_rows = self
                            .reader
                            .query(|db| {
                                db.query_map(
                                    "SELECT document_json FROM ret_search_documents
                                     WHERE source_key=?1
                                       AND (?2='null' OR project_key IN (SELECT value FROM json_each(?2)))
                                     ORDER BY document_key LIMIT 3",
                                    rusqlite::params![source_key, projects_json],
                                    |r| r.get::<_, String>(0),
                                )
                            })
                            .unwrap_or_default();
                        let bonus = -15.0 * f64::from(matched_count);
                        for raw in doc_rows {
                            if let Ok(doc) = serde_json::from_str::<SearchDocument>(&raw) {
                                candidates
                                    .entry(doc.document_key.clone())
                                    .and_modify(|(_, rank, _)| {
                                        if bonus - 5.0 < *rank {
                                            *rank = bonus - 5.0;
                                        }
                                    })
                                    .or_insert((doc, bonus, None));
                            }
                        }
                    }
                }
            }
            if source_keys.is_some() && candidates.is_empty() {
                let rows = self.reader.query(|db| db.query_map(
                    "SELECT d.document_json FROM ret_search_documents d
                     WHERE d.source_key IN (SELECT value FROM json_each(?1))
                       AND (?2='null' OR d.project_key IN (SELECT value FROM json_each(?2)))
                     ORDER BY d.document_key LIMIT 65",
                    rusqlite::params![sources_json, projects_json], |row| row.get::<_, String>(0),
                )).map_err(|_| RetrievalError::Persistence)?;
                occurrence_only = !rows.is_empty();
                if occurrence_only { gaps.push("occurrence_excerpt_without_term_match".into()); }
                if rows.len() > 64 { gaps.push("occurrence_excerpt_budget_reached".into()); }
                for raw in rows.into_iter().take(64) {
                    let doc: SearchDocument = serde_json::from_str(&raw).map_err(|_| RetrievalError::Persistence)?;
                    candidates.insert(doc.document_key.clone(), (doc, 0., None));
                }
            }
        }
        if expression.is_empty() && request.query.project_hint.is_none() && candidates.is_empty() {
            gaps.push("single_character_requires_known_alias_or_project_scope".into());
        }
        let mode = request.query.mode();
        if mode == QueryMode::PeriodEnumeration {
            gaps.push("fulltext_results_do_not_enumerate_the_whole_period".into());
        }
        if !request.query.event_refs.is_empty() {
            gaps.push("event_references_require_structured_retrieval".into());
        }
        let mut ordered = candidates.into_values().collect::<Vec<_>>();
        ordered
            .sort_by(|(a, ar, _), (b, br, _)| ar.total_cmp(br).then(a.document_key.cmp(&b.document_key)));
        let mut hits = vec![];
        let mut visible_quotes = BTreeSet::new();
        let mut matched_screen_ranges = BTreeSet::new();
        let mut matched_slim_screens = BTreeSet::new();
        let coalesce_frames = mode == QueryMode::Current && source_keys.is_none();
        for (document, rank, exact_span) in ordered {
            if !rank.is_finite() || document.tokenizer != TOKENIZER_ID {
                continue;
            }
            let EvidenceLocator::Text {
                unit,
                start_char,
                end_char,
            } = &document.reference.locator
            else {
                continue;
            };
            let chunk_chars = end_char - start_char;
            let mut label_matched = display_name_matched
                .contains(&document.reference.source.idempotency_key());
            let (from, end, resolved_source_text, screen_range, slim_screen) = if occurrence_only {
                let (from, end) = (0, chunk_chars.min(180));
                if from >= end {
                    continue;
                }
                let screen_range = document
                    .screen_text_sha256
                    .filter(|_| coalesce_frames)
                    .map(|digest| {
                        (
                            document.reference.source.device_id,
                            document.reference.source.stream_id,
                            document.project,
                            (from, end),
                            digest,
                        )
                    });
                if screen_range
                    .as_ref()
                    .is_some_and(|range| matched_screen_ranges.contains(range))
                {
                    continue;
                }
                let Some(resolved) = resolve_eligible(&document, request, &self.sources, &self.memory) else {
                    continue;
                };
                (from, end, resolved, screen_range, None)
            } else if !document.tokens.is_empty() {
                let (from, end) = if let Some(token) =
                    crate::recall_rank::literal_anchor(&document.tokens, &qtokens, &literal)
                {
                    (
                        token.start_char.saturating_sub(40),
                        token.end_char.saturating_add(80).min(chunk_chars),
                    )
                } else {
                    if !label_matched
                        && !informative_terms.is_empty()
                        && (request.query.use_scope != UseScope::LongTerm
                            || source_keys.is_some())
                        && let Ok(record) = self
                            .sources
                            .current(&document.reference.source, &request.query.use_scope)
                    {
                        let name = record.display_name.to_lowercase();
                        label_matched = informative_terms.iter().any(|t| name.contains(t));
                    }
                    if label_matched {
                        (0, chunk_chars.min(180))
                    } else {
                        continue;
                    }
                };
                if from >= end {
                    continue;
                }
                let screen_range = document
                    .screen_text_sha256
                    .filter(|_| coalesce_frames)
                    .map(|digest| {
                        (
                            document.reference.source.device_id,
                            document.reference.source.stream_id,
                            document.project,
                            (from, end),
                            digest,
                        )
                    });
                if screen_range
                    .as_ref()
                    .is_some_and(|range| matched_screen_ranges.contains(range))
                {
                    continue;
                }
                let Some(resolved) = resolve_eligible(&document, request, &self.sources, &self.memory) else {
                    continue;
                };
                (from, end, resolved, screen_range, None)
            } else {
                let slim_screen = document
                    .screen_text_sha256
                    .filter(|_| coalesce_frames)
                    .map(|digest| {
                        (
                            document.reference.source.device_id,
                            document.reference.source.stream_id,
                            document.project,
                            chunk_chars,
                            digest,
                        )
                    });
                if slim_screen
                    .as_ref()
                    .is_some_and(|key| matched_slim_screens.contains(key))
                {
                    continue;
                }
                let Some(resolved) = resolve_eligible(&document, request, &self.sources, &self.memory) else {
                    continue;
                };
                let Some(ref raw_text) = resolved.exact_text else {
                    continue;
                };
                let doc_tokens = tokenize(raw_text, &[])?;
                let (from, end) = if let Some(token) =
                    crate::recall_rank::literal_anchor(&doc_tokens, &qtokens, &literal)
                {
                    (
                        token.start_char.saturating_sub(40),
                        token.end_char.saturating_add(80).min(chunk_chars),
                    )
                } else if let Some((s, e)) = exact_span {
                    (
                        s.saturating_sub(40),
                        e.saturating_add(80).min(chunk_chars),
                    )
                } else {
                    if !label_matched
                        && !informative_terms.is_empty()
                        && (request.query.use_scope != UseScope::LongTerm
                            || source_keys.is_some())
                        && let Ok(record) = self
                            .sources
                            .current(&document.reference.source, &request.query.use_scope)
                    {
                        let name = record.display_name.to_lowercase();
                        label_matched = informative_terms.iter().any(|t| name.contains(t));
                    }
                    if label_matched {
                        (0, chunk_chars.min(180))
                    } else {
                        continue;
                    }
                };
                if from >= end {
                    continue;
                }
                (from, end, resolved, None, slim_screen)
            };
            let Some(source_text) = resolved_source_text.exact_text else {
                continue;
            };
            let source_text = Zeroizing::new(source_text);
            let length = (end - from) as usize;
            // The indexed span was just resolved at the requested revision and scope.
            let mut text = source_text.chars().skip(from as usize).take(length).collect::<String>();
            if text.chars().count() != length {
                text.zeroize();
                continue;
            }
            let reference = EvidenceRef {
                source: document.reference.source.clone(),
                source_revision: document.reference.source_revision.clone(),
                locator: EvidenceLocator::Text {
                    unit: unit.clone(),
                    start_char: start_char + from,
                    end_char: start_char + end,
                },
            };
            // Repeated frames in one window must not occupy the evidence list.
            // Historical queries keep each timestamp, and other windows stay independent.
            if resolved_source_text.source_kind == SourceKind::Screen && coalesce_frames {
                let digest: [u8; 32] = Sha256::digest(text.as_bytes()).into();
                let key = (
                    reference.source.device_id,
                    reference.source.stream_id,
                    document.project,
                    digest,
                );
                if let Some(range) = screen_range {
                    matched_screen_ranges.insert(range);
                }
                if let Some(slim) = slim_screen {
                    matched_slim_screens.insert(slim);
                }
                if !visible_quotes.insert(key) {
                    text.zeroize();
                    continue;
                }
            }
            hits.push(FulltextHit {
                document_key: document.document_key.clone(),
                reference,
                exact_text: text,
                project: document.project,
                rank,
            });
            if hits.len() == request.limit as usize {
                break;
            }
        }
        hits.sort_by(|a, b| {
            a.rank
                .total_cmp(&b.rank)
                .then(a.document_key.cmp(&b.document_key))
        });
        hits.truncate(request.limit as usize);
        if !self.query_live(request) {
            return Err(RetrievalError::Stale);
        }
        hits.retain(|h| scope_live(&h.reference, &request.query.use_scope, &self.sources));
        Ok(FulltextResult {
            query_id: request.query.query_id,
            query_revision: request.query.revision,
            hits,
            gaps,
            use_scope: request.query.use_scope.clone(),
            processing_epochs: request.processing_epochs.clone(),
        })
    }
    pub fn serialized_search(
        &self,
        request: &FulltextQuery,
    ) -> Result<Zeroizing<Vec<u8>>, RetrievalError> {
        let result = self.search(request)?;
        let bytes =
            Zeroizing::new(serde_json::to_vec(&result).map_err(|_| RetrievalError::Invalid)?);
        if !self.query_live(request)
            || result
                .hits
                .iter()
                .any(|h| !scope_live(&h.reference, &request.query.use_scope, &self.sources))
        {
            return Err(RetrievalError::Stale);
        }
        Ok(bytes)
    }
    pub fn end_run(&self, run: RunId) -> Result<(), RetrievalError> {
        let _edit = self.edits.lock().map_err(|_| RetrievalError::Persistence)?;
        self.temporary
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .remove(&run);
        self.temporary_operations
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .remove(&run);
        Ok(())
    }
}
