//! SQLite-persisted Knowledge Base store (owner: KBG, encrypted inside the profile DB).
use crate::profile::LocalProfile;
use chrono::{NaiveDate, NaiveTime, TimeZone};
use memoweave_desktop::{UiError, error};
use memoweave_domain::*;
use memoweave_policy::Stage;
use memoweave_storage::{CommandSpec, ModuleWriter, ReadView, rusqlite};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[path = "../kb_store_schema.rs"]
mod schema;
#[path = "../kb_store_timeline.rs"]
mod timeline;
#[path = "../kb_store_vectors.rs"]
mod vectors;

mod batch;
mod merges;
mod nodes;
#[allow(dead_code)]
mod weave;

pub use schema::*;
pub(crate) use batch::ActiveKbNodeLookup;
pub(crate) use timeline::CompositeNativeTimelineSource;
pub(crate) use vectors::{remove_node_index_tx, sync_node_index_tx};

pub(crate) type KbEmbedderProvider =
    Arc<dyn Fn() -> Option<Arc<dyn crate::kb_index::KbTextEmbedder>> + Send + Sync>;

pub(crate) struct KbStore {
    pub(super) writer: ModuleWriter,
    pub(super) reader: ReadView,
    pub(super) profile: Arc<LocalProfile>,
    embedder_provider: std::sync::OnceLock<KbEmbedderProvider>,
    mutation_gen: AtomicU64,
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn parse_occurred_ms(date: &str, time: &str) -> Result<i64, UiError> {
    let d = NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d")
        .map_err(|_| error("invalid_date", "请输入有效的日期（YYYY-MM-DD）。"))?;
    let t = if time.trim().is_empty() {
        NaiveTime::from_hms_opt(9, 0, 0).unwrap()
    } else {
        NaiveTime::parse_from_str(time.trim(), "%H:%M")
            .or_else(|_| NaiveTime::parse_from_str(time.trim(), "%H:%M:%S"))
            .map_err(|_| error("invalid_time", "请输入有效的时间（HH:mm）。"))?
    };
    let dt = chrono_tz::Asia::Shanghai
        .from_local_datetime(&d.and_time(t))
        .earliest()
        .ok_or_else(|| error("invalid_date", "无法解析所选日期时间。"))?;
    Ok(dt.to_utc().timestamp_millis())
}

pub(super) fn kb_err() -> UiError {
    error("kb_storage_error", "知识库持久化操作失败，请稍后重试。")
}

pub(super) fn input_hash<T: Serialize + ?Sized>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}

impl KbStore {
    pub fn new(profile: Arc<LocalProfile>) -> Result<Arc<Self>, UiError> {
        let storage = profile.storage();
        let writer = storage.module_writer("KBG").map_err(|_| kb_err())?;
        let reader = storage.read_view();
        Ok(Arc::new(Self {
            writer,
            reader,
            profile,
            embedder_provider: std::sync::OnceLock::new(),
            mutation_gen: AtomicU64::new(0),
        }))
    }

    /// Monotonically incremented on every committed KBG mutation so read caches
    /// (e.g. ASR hotword terms) invalidate immediately when KB data changes.
    #[allow(dead_code)]
    pub(crate) fn mutation_generation(&self) -> u64 {
        self.mutation_gen.load(Ordering::Acquire)
    }

    /// Lock-free global SQLite commit sequence covering ALL owners (`KBG`, `MEM`,
    /// `ING`, `UND`, `STO`) so hotword caches can safely cache empty KBs while
    /// invalidating instantaneously on any KBG or MEM entity mutation.
    pub(crate) fn storage_memory_seq(&self) -> u64 {
        self.profile.storage().committed_memory_seq()
    }

    pub(crate) fn set_embedder_provider(&self, provider: KbEmbedderProvider) {
        let _ = self.embedder_provider.set(provider);
    }

    pub(crate) fn active_embedder(&self) -> Option<Arc<dyn crate::kb_index::KbTextEmbedder>> {
        self.embedder_provider.get().and_then(|f| f())
    }

    pub fn is_readable(&self) -> bool {
        self.profile.memory_allowed(Stage::QueryDisplay)
    }

    pub(crate) fn storage_reader(&self) -> &ReadView {
        &self.reader
    }

    pub(crate) fn commit_kbg<T: Serialize + ?Sized>(
        &self,
        op: &str,
        payload: &T,
        apply: impl FnOnce(&memoweave_storage::TxContext<'_>) -> memoweave_storage::Result<serde_json::Value>,
    ) -> Result<serde_json::Value, UiError> {
        self.commit(op, payload, apply)
    }

    /// Background KBG mutation that yields cleanly to interactive user writes.
    pub(crate) fn commit_kbg_background<T: Serialize + ?Sized>(
        &self,
        op: &str,
        payload: &T,
        apply: impl FnOnce(&memoweave_storage::TxContext<'_>) -> memoweave_storage::Result<serde_json::Value>,
    ) -> Result<serde_json::Value, UiError> {
        self.commit_background(op, payload, apply)
    }

    pub(super) fn write_epochs(&self) -> Result<Epochs, UiError> {
        if !self.profile.memory_allowed(Stage::Persist) {
            return Err(error("memory_disabled", "请先开启本机工作记忆后再修改知识库。"));
        }
        Ok(self
            .profile
            .policy()
            .cache_stamp()
            .map(|s| s.epochs)
            .unwrap_or(Epochs {
                policy: 1,
                deletion: 1,
            }))
    }

    pub(super) fn commit<T: Serialize + ?Sized>(
        &self,
        op: &str,
        payload: &T,
        apply: impl FnOnce(&memoweave_storage::TxContext<'_>) -> memoweave_storage::Result<serde_json::Value>,
    ) -> Result<serde_json::Value, UiError> {
        let epochs = self.write_epochs()?;
        let spec = CommandSpec {
            idempotency_key: format!("kbg:{op}:{}", RunId::new()),
            input_hash: input_hash(payload),
            epochs,
            compare_and_swap: vec![],
        };
        let receipt = self
            .writer
            .command(&spec, || Ok(()), apply)
            .map_err(|_| kb_err())?;
        self.mutation_gen.fetch_add(1, Ordering::Release);
        Ok(receipt.result)
    }

    pub(super) fn commit_background<T: Serialize + ?Sized>(
        &self,
        op: &str,
        payload: &T,
        apply: impl FnOnce(&memoweave_storage::TxContext<'_>) -> memoweave_storage::Result<serde_json::Value>,
    ) -> Result<serde_json::Value, UiError> {
        let epochs = self.write_epochs()?;
        let spec = CommandSpec {
            idempotency_key: format!("kbg:{op}:{}", RunId::new()),
            input_hash: input_hash(payload),
            epochs,
            compare_and_swap: vec![],
        };
        let receipt = self
            .writer
            .command_background(&spec, || Ok(()), apply)
            .map_err(|_| kb_err())?;
        self.mutation_gen.fetch_add(1, Ordering::Release);
        Ok(receipt.result)
    }

    /// Best-effort read-only lookup of a non-redirected `mem_entities` row for an `entity:<uuid>`
    /// node ID so KBG FTS5 indexing and `kb_context` can serve confirmed system entities with
    /// user overrides seamlessly.
    pub fn get_memory_entity_base(&self, node_id: &str) -> Option<(String, String, Vec<String>)> {
        let eid = node_id.strip_prefix("entity:")?;
        let raw = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT current_json FROM mem_entities WHERE entity_id=?1",
                    [eid],
                    |r| r.get::<_, String>(0),
                )
            })
            .ok()?
            .into_iter()
            .next()?;
        let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
        let ent = val.get("entity")?;
        if !ent.get("redirected_to").is_none_or(serde_json::Value::is_null) {
            return None;
        }
        let name = ent.get("name")?.as_str()?.trim().to_owned();
        if name.is_empty() {
            return None;
        }
        let kind = ent
            .get("kind")
            .and_then(|v| v.as_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| "topic".into());
        let aliases = ent
            .get("aliases")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| {
                        v.as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some((kind, name, aliases))
    }

    pub fn resolve_merge_target(merges: &BTreeMap<String, String>, id: &str) -> String {
        let mut cur = id.to_owned();
        for _ in 0..16 {
            match merges.get(&cur) {
                Some(next) if next != &cur => cur = next.clone(),
                _ => break,
            }
        }
        cur
    }
}
