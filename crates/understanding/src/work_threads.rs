//! UND-owned aggregates. Source bytes/evidence remain owned by ING.
use crate::{episodes::*, *};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::UseScope;
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex},
};
use zeroize::Zeroize;
#[path = "episode_lifecycle.rs"]
mod lifecycle;

pub type ObservationGate = Arc<dyn Fn(&ObservationInput) -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadRecord {
    pub thread: WorkThread,
    pub binding: Option<TopicBinding>,
    pub use_scope: UseScope,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservationCommit {
    pub observation_key: String,
    pub observation_revision: u64,
    pub episode_id: EntityId,
    pub thread_ids: Vec<EntityId>,
    pub changed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpisodePage {
    pub items: Vec<EpisodeView>,
    pub next: Option<EntityId>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitEpisodeCommand {
    pub operation_id: JobId,
    pub episode_id: EntityId,
    pub selected_keys: Vec<String>,
    pub confirmation: EvidenceRef,
    pub use_scope: UseScope,
    pub processing_epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitEpisodeCommit {
    pub original_episode: EntityId,
    pub new_episode: EntityId,
    pub moved_observations: Vec<String>,
}
pub fn split_confirmation(episode_id: EntityId, keys: &[String]) -> String {
    let mut keys = keys.to_vec();
    keys.sort();
    json!({"action":"split_episode","episode_id":episode_id,"observation_keys":keys}).to_string()
}
#[derive(Default)]
struct RunState {
    observations: BTreeMap<String, ObservationRecord>,
    episodes: BTreeMap<EntityId, EpisodeRecord>,
    threads: BTreeMap<EntityId, ThreadRecord>,
    summaries: BTreeMap<EntityId, EpisodeSummary>,
    summary_history: BTreeMap<(JobId, EntityId), EpisodeSummary>,
    group_history: BTreeMap<JobId, serde_json::Value>,
}
impl Drop for RunState {
    fn drop(&mut self) {
        for r in self.observations.values_mut() {
            r.input.lane.zeroize();
            if let Some(t) = &mut r.input.topic {
                t.objective.zeroize();
            }
        }
        for t in self.threads.values_mut() {
            t.thread.objective.zeroize();
            if let Some(b) = &mut t.binding {
                b.objective.zeroize();
            }
        }
        for s in self.summaries.values_mut() {
            s.text.zeroize();
        }
        for s in self.summary_history.values_mut() {
            s.text.zeroize();
        }
    }
}
pub struct EpisodeStore {
    pub(crate) writer: ModuleWriter,
    pub(crate) reader: ReadView,
    pub(crate) sources: Arc<SourceStore>,
    gate: ObservationGate,
    writes: Mutex<()>,
    runs: Mutex<BTreeMap<RunId, RunState>>,
}
fn failed(_: impl std::fmt::Display) -> UnderstandingError {
    UnderstandingError::Persistence
}
fn decode<T: DeserializeOwned>(raw: &str) -> Result<T, UnderstandingError> {
    serde_json::from_str(raw).map_err(failed)
}
fn encoded<T: Serialize>(value: &T) -> Result<String, UnderstandingError> {
    serde_json::to_string(value).map_err(failed)
}
pub fn migration() -> Migration {
    Migration {
        owner: "UND",
        version: 1,
        tables: &[
            "und_observations",
            "und_observation_history",
            "und_episodes",
            "und_threads",
            "und_thread_episodes",
            "und_summaries",
            "und_summary_history",
            "und_group_history",
        ],
        sql: include_str!("../migrations/001_episodes.sql"),
    }
}
impl EpisodeStore {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        sources: Arc<SourceStore>,
        gate: ObservationGate,
    ) -> Self {
        Self {
            writer,
            reader,
            sources,
            gate,
            writes: Mutex::new(()),
            runs: Mutex::new(BTreeMap::new()),
        }
    }
    fn observation_raw(
        &self,
        key: &str,
        scope: &UseScope,
    ) -> Result<Option<ObservationRecord>, UnderstandingError> {
        if let UseScope::RunOnly { run_id } = scope {
            return Ok(self
                .runs
                .lock()
                .map_err(failed)?
                .get(run_id)
                .and_then(|s| s.observations.get(key))
                .cloned());
        }
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT record_json FROM und_observations WHERE observation_key=?1",
                    [key],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(failed)?;
        rows.first().map(|r| decode(r)).transpose()
    }
    fn episode_raw(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<Option<EpisodeRecord>, UnderstandingError> {
        let result = if let UseScope::RunOnly { run_id } = scope {
            self.runs
                .lock()
                .map_err(failed)?
                .get(run_id)
                .and_then(|s| s.episodes.get(&id))
                .cloned()
        } else {
            let rows = self
                .reader
                .query(|c| {
                    c.query_map(
                        "SELECT record_json FROM und_episodes WHERE episode_id=?1",
                        [id.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(failed)?;
            rows.first()
                .map(|r| decode::<EpisodeRecord>(r))
                .transpose()?
        };
        if result.as_ref().is_some_and(|r| r.use_scope != *scope) {
            return Err(UnderstandingError::Unavailable);
        }
        Ok(result)
    }
    fn candidates(
        &self,
        input: &ObservationInput,
        v: &VerifiedInput,
    ) -> Result<Vec<EpisodeRecord>, UnderstandingError> {
        let Some(_) = v.range_ms else {
            return Ok(vec![]);
        };
        if let UseScope::RunOnly { run_id } = input.use_scope {
            return Ok(self
                .runs
                .lock()
                .map_err(failed)?
                .get(&run_id)
                .and_then(|s| {
                    s.episodes
                        .values()
                        .filter(|e| e.track_key == v.track_key)
                        .max_by_key(|e| e.end_ms)
                })
                .filter(|e| can_extend(e, input, v))
                .cloned()
                .into_iter()
                .collect());
        }
        let rows=self.reader.query(|c|c.query_map("SELECT record_json FROM und_episodes WHERE track_key=?1 ORDER BY end_ms DESC LIMIT 1",[&v.track_key],|r|r.get::<_,String>(0))).map_err(failed)?;
        let mut result = vec![];
        for raw in rows {
            let e = decode(&raw)?;
            if can_extend(&e, input, v) {
                result.push(e);
            }
        }
        Ok(result)
    }
    fn thread_for_topic(
        &self,
        key: &str,
        scope: &UseScope,
    ) -> Result<Option<ThreadRecord>, UnderstandingError> {
        if let UseScope::RunOnly { run_id } = scope {
            return Ok(self
                .runs
                .lock()
                .map_err(failed)?
                .get(run_id)
                .and_then(|s| {
                    s.threads
                        .values()
                        .find(|t| t.binding.as_ref().is_some_and(|b| topic_key(b) == key))
                })
                .cloned());
        }
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT record_json FROM und_threads WHERE topic_key=?1",
                    [key],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(failed)?;
        rows.first().map(|r| decode(r)).transpose()
    }
    fn live(&self, input: &ObservationInput) -> bool {
        (self.gate)(input)
            && self.lifecycle_input_allowed(input)
            && verify_input(input, &self.sources).is_ok()
    }
    fn lifecycle_input_allowed(&self, input: &ObservationInput) -> bool {
        let refs = std::iter::once(&input.evidence)
            .chain(input.topic.iter().flat_map(|t| &t.evidence))
            .collect::<Vec<_>>();
        crate::lifecycle::references_allowed(&self.reader, &refs)
    }
    pub fn ingest(&self, input: ObservationInput) -> Result<ObservationCommit, UnderstandingError> {
        let _lock = self.writes.lock().map_err(failed)?;
        let verified = verify_input(&input, &self.sources)?;
        if !(self.gate)(&input) || !self.lifecycle_input_allowed(&input) {
            return Err(UnderstandingError::Unavailable);
        }
        let key = input.key();
        let fingerprint = input.fingerprint();
        let old = self.observation_raw(&key, &input.use_scope)?;
        if let Some(old) = &old
            && old.fingerprint == fingerprint
        {
            let episode = self
                .episode_raw(old.episode_id, &input.use_scope)?
                .ok_or(UnderstandingError::Persistence)?;
            return Ok(ObservationCommit {
                observation_key: key,
                observation_revision: old.revision,
                episode_id: old.episode_id,
                thread_ids: episode.episode.thread_ids,
                changed: false,
            });
        }
        let mut detached = None;
        let mut episode = if let Some(old) = &old {
            let mut e = self
                .episode_raw(old.episode_id, &input.use_scope)?
                .ok_or(UnderstandingError::Persistence)?;
            if e.track_key == verified.track_key && e.topic_key == input.strong_topic_key() {
                Some(e)
            } else {
                e.observation_keys.retain(|k| k != &key);
                e.episode.observations.retain(|r| {
                    r.source != old.input.evidence.source || r.locator != old.input.evidence.locator
                });
                e.revision += 1;
                let members = e
                    .observation_keys
                    .iter()
                    .map(|k| {
                        self.observation_raw(k, &input.use_scope)?
                            .ok_or(UnderstandingError::Persistence)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                rebuild_episode(&mut e, &members);
                detached = Some(e);
                None
            }
        } else {
            let matches = self.candidates(&input, &verified)?;
            if matches.len() == 1 {
                matches.into_iter().next()
            } else {
                None
            }
        };
        let mut thread = None;
        if episode.is_none() {
            let topic_key = input.strong_topic_key();
            let existing = topic_key
                .as_deref()
                .map(|k| self.thread_for_topic(k, &input.use_scope))
                .transpose()?
                .flatten();
            let t = existing.unwrap_or_else(|| ThreadRecord {
                thread: WorkThread {
                    id: EntityId::new(),
                    project: input
                        .topic
                        .as_ref()
                        .filter(|t| t.strength != LinkStrength::Possible)
                        .and_then(|t| t.project),
                    objective: input
                        .topic
                        .as_ref()
                        .filter(|t| t.strength != LinkStrength::Possible)
                        .map_or_else(|| "待核对目标".into(), |t| t.objective.clone()),
                    episodes: vec![],
                    object_ids: input
                        .topic
                        .as_ref()
                        .filter(|t| t.strength != LinkStrength::Possible)
                        .map_or(vec![], |t| t.object_ids.clone()),
                    possible_links: input.possible_thread_ids.clone(),
                },
                binding: input
                    .topic
                    .clone()
                    .filter(|t| t.strength != LinkStrength::Possible),
                use_scope: input.use_scope.clone(),
            });
            episode = Some(EpisodeRecord {
                episode: Episode {
                    id: EntityId::new(),
                    observations: vec![],
                    occurred: verified.occurred.clone(),
                    thread_ids: vec![t.thread.id],
                    summary_dependency: None,
                },
                revision: 0,
                observation_keys: vec![],
                track_key: verified.track_key.clone(),
                topic_key,
                start_ms: None,
                end_ms: None,
                use_scope: input.use_scope.clone(),
            });
            thread = Some(t);
        }
        let mut episode = episode.unwrap();
        let observation = ObservationRecord {
            key: key.clone(),
            revision: old.as_ref().map_or(1, |o| o.revision + 1),
            input: input.clone(),
            episode_id: episode.episode.id,
            canonical_group: verified.canonical_group,
            occurred: verified.occurred,
            range_ms: verified.range_ms,
            fingerprint: fingerprint.clone(),
        };
        if !episode.observation_keys.contains(&key) {
            episode.observation_keys.push(key.clone());
        }
        // Rebuild from current observation revisions, never append another support for a retry.
        let members = self.members_with(&episode, &observation)?;
        rebuild_episode(&mut episode, &members);
        episode.revision += 1;
        let commit = ObservationCommit {
            observation_key: key.clone(),
            observation_revision: observation.revision,
            episode_id: episode.episode.id,
            thread_ids: episode.episode.thread_ids.clone(),
            changed: true,
        };
        if let UseScope::RunOnly { run_id } = input.use_scope {
            if !self.live(&input) {
                return Err(UnderstandingError::Unavailable);
            }
            let mut runs = self.runs.lock().map_err(failed)?;
            let state = runs.entry(run_id).or_default();
            state.observations.insert(key, observation);
            state.summaries.remove(&episode.episode.id);
            if let Some(e) = detached {
                state.episodes.insert(e.episode.id, e);
            }
            if let Some(mut t) = thread {
                if !t.thread.episodes.contains(&episode.episode.id) {
                    t.thread.episodes.push(episode.episode.id);
                }
                state.threads.insert(t.thread.id, t);
            } else {
                for id in &episode.episode.thread_ids {
                    if let Some(t) = state.threads.get_mut(id)
                        && !t.thread.episodes.contains(&episode.episode.id)
                    {
                        t.thread.episodes.push(episode.episode.id);
                    }
                }
            }
            state.episodes.insert(episode.episode.id, episode);
            return Ok(commit);
        }
        let spec = CommandSpec {
            idempotency_key: format!("und:observe:{}:{key}", input.operation_id),
            input_hash: fingerprint,
            epochs: input.processing_epochs.clone(),
            compare_and_swap: vec![],
        };
        let obs_json = encoded(&observation)?;
        let episode_json = encoded(&episode)?;
        self.writer.command(&spec,||if self.live(&input){Ok(())}else{Err(StorageError::Rejected("observation_revoked".into()))},|tx|{
            tx.execute("INSERT INTO und_observations VALUES(?1,?2,?3,?4) ON CONFLICT(observation_key) DO UPDATE SET fingerprint=excluded.fingerprint,episode_id=excluded.episode_id,record_json=excluded.record_json",rusqlite::params![key,observation.fingerprint,episode.episode.id.to_string(),obs_json])?;
            tx.execute("INSERT INTO und_observation_history VALUES(?1,?2,?3)",rusqlite::params![key,observation.revision as i64,obs_json])?;
            if let Some(e)=&detached{save_episode(tx,e)?;tx.execute("DELETE FROM und_summaries WHERE episode_id=?1",[e.episode.id.to_string()])?;}
            tx.execute("INSERT INTO und_episodes VALUES(?1,?2,?3,?4,?5) ON CONFLICT(episode_id) DO UPDATE SET start_ms=excluded.start_ms,end_ms=excluded.end_ms,record_json=excluded.record_json",rusqlite::params![episode.episode.id.to_string(),episode.track_key,episode.start_ms,episode.end_ms,episode_json])?;
            if let Some(t)=&thread {tx.execute("INSERT INTO und_threads VALUES(?1,?2,?3) ON CONFLICT(thread_id) DO NOTHING",rusqlite::params![t.thread.id.to_string(),t.binding.as_ref().map(topic_key),serde_json::to_string(t).unwrap()])?;}
            for id in &episode.episode.thread_ids {tx.execute("INSERT OR IGNORE INTO und_thread_episodes VALUES(?1,?2)",[id.to_string(),episode.episode.id.to_string()])?;}
            tx.execute("DELETE FROM und_summaries WHERE episode_id=?1",[episode.episode.id.to_string()])?;
            tx.emit("work.observation.changed",json!({"observation_key":key,"revision":observation.revision,"episode_id":episode.episode.id,"thread_ids":episode.episode.thread_ids}))?;
            Ok(serde_json::to_value(&commit).unwrap())
        }).map_err(failed)?;
        Ok(commit)
    }
    fn members_with(
        &self,
        e: &EpisodeRecord,
        new: &ObservationRecord,
    ) -> Result<Vec<ObservationRecord>, UnderstandingError> {
        e.observation_keys
            .iter()
            .map(|key| {
                if key == &new.key {
                    Ok(new.clone())
                } else {
                    self.observation_raw(key, &e.use_scope)?
                        .ok_or(UnderstandingError::Persistence)
                }
            })
            .collect()
    }
    /// Stable-ID paging of current authorized long-term episodes. An unavailable
    /// row still advances the cursor; a refresh sees newly inserted earlier IDs.
    pub fn long_term_page(
        &self,
        after: Option<EntityId>,
        limit: u32,
    ) -> Result<EpisodePage, UnderstandingError> {
        if limit == 0 || limit > 100 {
            return Err(UnderstandingError::Invalid);
        }
        let cursor = after.map(|id| id.to_string()).unwrap_or_default();
        let rows:Vec<String>=self.reader.query(|c|c.query_map("SELECT episode_id FROM und_episodes WHERE episode_id>?1 ORDER BY episode_id LIMIT ?2",(cursor,limit+1),|r|r.get(0))).map_err(failed)?;
        let more = rows.len() > limit as usize;
        let mut next = None;
        let mut items = vec![];
        for value in rows.into_iter().take(limit as usize) {
            let id: EntityId = serde_json::from_value(json!(value)).map_err(failed)?;
            next = Some(id);
            match self.episode(id, &UseScope::LongTerm) {
                Ok(item) => items.push(item),
                Err(UnderstandingError::Unavailable) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(EpisodePage {
            items,
            next: if more { next } else { None },
        })
    }
    pub fn episode(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<EpisodeView, UnderstandingError> {
        self.episode_view(id, scope, None)
    }
    fn episode_view(
        &self,
        id: EntityId,
        scope: &UseScope,
        validated_thread: Option<&ThreadRecord>,
    ) -> Result<EpisodeView, UnderstandingError> {
        let mut e = self
            .episode_raw(id, scope)?
            .ok_or(UnderstandingError::Unavailable)?;
        let mut groups = BTreeSet::new();
        let mut unavailable = 0;
        let mut valid = vec![];
        let mut keys = vec![];
        let mut members = vec![];
        let mut topic_refs = HashMap::new();
        if let Some(binding) = validated_thread.and_then(|t| t.binding.as_ref()) {
            topic_refs.extend(binding.evidence.iter().cloned().map(|r| (r, true)));
        }
        let mut current_topic_ref = |reference: &EvidenceRef| {
            *topic_refs
                .entry(reference.clone())
                .or_insert_with(|| self.references_current(std::slice::from_ref(reference), scope))
        };
        let mut unavailable_topic = false;
        for key in &e.observation_keys {
            let Some(mut o) = self.observation_raw(key, scope)? else {
                return Err(UnderstandingError::Persistence);
            };
            if crate::lifecycle::references_allowed(&self.reader, &[&o.input.evidence])
                && let Ok(resolved) = self.sources.resolve(&o.input.evidence, scope)
                && resolved.current_revision == o.input.evidence.source_revision
            {
                groups.insert(resolved.canonical_group);
                valid.push(o.input.evidence.clone());
                keys.push(key.clone());
                if o.input
                    .topic
                    .as_ref()
                    .is_some_and(|topic| !topic.evidence.iter().all(&mut current_topic_ref))
                {
                    unavailable_topic = true;
                    o.input.topic = None;
                }
                members.push(o);
            } else {
                unavailable += 1;
            }
        }
        if valid.is_empty() {
            return Err(UnderstandingError::Unavailable);
        }
        e.episode.observations = valid;
        e.observation_keys = keys;
        rebuild_episode(&mut e, &members);
        if let Some(topic_key) = &e.topic_key {
            if members
                .iter()
                .any(|o| o.input.strong_topic_key().as_ref() == Some(topic_key))
            {
                e.episode.thread_ids.retain(|id| {
                    validated_thread.is_some_and(|thread| thread.thread.id == *id)
                        || self.thread_record(*id, scope).is_ok_and(|thread| {
                            thread.binding.as_ref().is_some_and(|binding| {
                                binding.evidence.iter().all(&mut current_topic_ref)
                            })
                        })
                });
            } else {
                e.episode.thread_ids.clear();
            }
            if e.episode.thread_ids.is_empty() {
                e.topic_key = None;
                unavailable_topic = true;
            }
        }
        let summary = if unavailable > 0 || unavailable_topic || validated_thread.is_some() {
            None
        } else {
            self.summary_raw(id, scope)?
                .filter(|s| self.references_current(&s.dependencies, scope))
        };
        e.episode.summary_dependency = summary.as_ref().map(|s| s.revision.clone());
        Ok(EpisodeView {
            record: e,
            independent_support_groups: groups.len(),
            unavailable_observations: unavailable,
            summary,
        })
    }
    pub fn thread(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<ThreadRecord, UnderstandingError> {
        let mut thread = self.thread_record(id, scope)?;
        let proof_current = |thread: &ThreadRecord| {
            thread
                .binding
                .as_ref()
                .is_none_or(|binding| self.references_current(&binding.evidence, scope))
        };
        if !proof_current(&thread) {
            return Err(UnderstandingError::Unavailable);
        }
        if matches!(scope, UseScope::LongTerm) {
            let rows=self.reader.query(|c|c.query_map("SELECT episode_id FROM und_thread_episodes WHERE thread_id=?1 ORDER BY episode_id",[id.to_string()],|r|r.get::<_,String>(0))).map_err(failed)?;
            thread.thread.episodes = rows
                .into_iter()
                .map(|s| serde_json::from_value(json!(s)).map_err(failed))
                .collect::<Result<_, _>>()?;
        }
        let episodes = std::mem::take(&mut thread.thread.episodes);
        thread.thread.episodes = episodes
            .into_iter()
            .filter(|e| {
                self.episode_view(*e, scope, Some(&thread))
                    .is_ok_and(|view| view.record.episode.thread_ids.contains(&id))
            })
            .collect();
        if thread.thread.episodes.is_empty() || !proof_current(&thread) {
            return Err(UnderstandingError::Unavailable);
        }
        Ok(thread)
    }
    fn references_current(&self, evidence: &[EvidenceRef], scope: &UseScope) -> bool {
        crate::lifecycle::references_allowed(&self.reader, &evidence.iter().collect::<Vec<_>>())
            && evidence.iter().all(|reference| {
                self.sources
                    .resolve(reference, scope)
                    .is_ok_and(|r| r.current_revision == reference.source_revision)
            })
    }
    fn thread_record(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<ThreadRecord, UnderstandingError> {
        let thread = if let UseScope::RunOnly { run_id } = scope {
            self.runs
                .lock()
                .map_err(failed)?
                .get(run_id)
                .and_then(|s| s.threads.get(&id))
                .cloned()
                .ok_or(UnderstandingError::Unavailable)?
        } else {
            let rows = self
                .reader
                .query(|c| {
                    c.query_map(
                        "SELECT record_json FROM und_threads WHERE thread_id=?1",
                        [id.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(failed)?;
            decode(rows.first().ok_or(UnderstandingError::Unavailable)?)?
        };
        if thread.use_scope != *scope {
            return Err(UnderstandingError::Unavailable);
        }
        Ok(thread)
    }
    fn summary_raw(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<Option<EpisodeSummary>, UnderstandingError> {
        if let UseScope::RunOnly { run_id } = scope {
            return Ok(self
                .runs
                .lock()
                .map_err(failed)?
                .get(run_id)
                .and_then(|s| s.summaries.get(&id))
                .cloned());
        }
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT record_json FROM und_summaries WHERE episode_id=?1",
                    [id.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(failed)?;
        rows.first().map(|r| decode(r)).transpose()
    }
    pub fn summarize(
        &self,
        job: JobId,
        id: EntityId,
        scope: &UseScope,
        text: String,
        model_identity: String,
        processing_epochs: Epochs,
    ) -> Result<EpisodeSummary, UnderstandingError> {
        if text.trim().is_empty()
            || text.len() > 8192
            || model_identity.is_empty()
            || model_identity.len() > 256
        {
            return Err(UnderstandingError::Invalid);
        }
        let _lock = self.writes.lock().map_err(failed)?;
        let episode = self
            .episode_raw(id, scope)?
            .ok_or(UnderstandingError::Unavailable)?;
        let mut inputs = vec![];
        for key in &episode.observation_keys {
            let mut input = self
                .observation_raw(key, scope)?
                .ok_or(UnderstandingError::Persistence)?
                .input;
            input.operation_id = job;
            input.processing_epochs = processing_epochs.clone();
            inputs.push(input);
        }
        let live = || inputs.iter().all(|i| self.live(i));
        if !live() {
            return Err(UnderstandingError::Unavailable);
        }
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(&text, &model_identity, &episode.episode.observations))
                    .unwrap()
            )
        );
        let replay = if let UseScope::RunOnly { run_id } = scope {
            self.runs
                .lock()
                .map_err(failed)?
                .get(run_id)
                .and_then(|s| s.summary_history.get(&(job, id)))
                .cloned()
        } else {
            let rows=self.reader.query(|c|c.query_map("SELECT record_json FROM und_summary_history WHERE operation_id=?1 AND episode_id=?2",[job.to_string(),id.to_string()],|r|r.get::<_,String>(0))).map_err(failed)?;
            rows.first()
                .map(|r| decode::<EpisodeSummary>(r))
                .transpose()?
        };
        if let Some(replay) = replay {
            return if replay.input_fingerprint == fingerprint
                && self.references_current(&replay.dependencies, scope)
            {
                Ok(replay)
            } else {
                Err(UnderstandingError::Invalid)
            };
        }
        let previous = self.summary_raw(id, scope)?;
        let mut dependencies = episode.episode.observations.clone();
        let mut seen = dependencies.iter().cloned().collect::<HashSet<_>>();
        for reference in inputs
            .iter()
            .filter_map(|input| input.topic.as_ref())
            .flat_map(|topic| &topic.evidence)
        {
            if seen.insert(reference.clone()) {
                dependencies.push(reference.clone());
            }
        }
        let summary = EpisodeSummary {
            operation_id: job,
            input_fingerprint: fingerprint.clone(),
            revision: RevisionRef {
                entity_id: id,
                revision_id: RevisionId::new(),
                number: previous.map_or(1, |s| s.revision.number + 1),
            },
            episode_id: id,
            text,
            model_identity,
            dependencies,
        };
        if let UseScope::RunOnly { run_id } = scope {
            if !live() {
                return Err(UnderstandingError::Unavailable);
            }
            let mut runs = self.runs.lock().map_err(failed)?;
            let state = runs.entry(*run_id).or_default();
            state.summaries.insert(id, summary.clone());
            state.summary_history.insert((job, id), summary.clone());
            return Ok(summary);
        }
        let body = encoded(&summary)?;
        let spec = CommandSpec {
            idempotency_key: format!("und:summary:{job}:{id}"),
            input_hash: fingerprint,
            epochs: inputs
                .first()
                .ok_or(UnderstandingError::Invalid)?
                .processing_epochs
                .clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if live(){Ok(())}else{Err(StorageError::Rejected("summary_revoked".into()))},|tx|{tx.execute("INSERT INTO und_summaries VALUES(?1,?2) ON CONFLICT(episode_id) DO UPDATE SET record_json=excluded.record_json",[id.to_string(),body.clone()])?;tx.execute("INSERT INTO und_summary_history VALUES(?1,?2,?3)",[job.to_string(),id.to_string(),body])?;tx.emit("work.summary.changed",json!({"episode_id":id,"revision":summary.revision}))?;Ok(json!({"revision":summary.revision}))}).map_err(failed)?;
        Ok(summary)
    }
    pub fn split(
        &self,
        command: SplitEpisodeCommand,
    ) -> Result<SplitEpisodeCommit, UnderstandingError> {
        let _lock = self.writes.lock().map_err(failed)?;
        let witness_ok = || {
            self.sources
                .resolve(&command.confirmation, &command.use_scope)
                .is_ok_and(|r| {
                    r.source_kind == SourceKind::UserCorrection
                        && r.current_revision == command.confirmation.source_revision
                        && r.exact_text.as_deref()
                            == Some(
                                split_confirmation(command.episode_id, &command.selected_keys)
                                    .as_str(),
                            )
                })
        };
        if !witness_ok() {
            return Err(UnderstandingError::Unavailable);
        }
        let hash = format!("{:x}", Sha256::digest(encoded(&command)?));
        let previous = if let UseScope::RunOnly { run_id } = command.use_scope {
            self.runs
                .lock()
                .map_err(failed)?
                .get(&run_id)
                .and_then(|s| s.group_history.get(&command.operation_id))
                .cloned()
        } else {
            let rows = self
                .reader
                .query(|c| {
                    c.query_map(
                        "SELECT record_json FROM und_group_history WHERE operation_id=?1",
                        [command.operation_id.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(failed)?;
            rows.first()
                .map(|r| decode::<serde_json::Value>(r))
                .transpose()?
        };
        if let Some(previous) = previous {
            if previous["input_hash"] != hash {
                return Err(UnderstandingError::Invalid);
            }
            return serde_json::from_value(previous["commit"].clone()).map_err(failed);
        }
        let mut original = self
            .episode_raw(command.episode_id, &command.use_scope)?
            .ok_or(UnderstandingError::Unavailable)?;
        let selected: BTreeSet<_> = command.selected_keys.iter().cloned().collect();
        if selected.is_empty()
            || selected.len() != command.selected_keys.len()
            || selected.len() >= original.observation_keys.len()
            || selected
                .iter()
                .any(|k| !original.observation_keys.contains(k))
        {
            return Err(UnderstandingError::Invalid);
        }
        let mut moved = vec![];
        let mut remaining = vec![];
        for key in &original.observation_keys {
            let item = self
                .observation_raw(key, &command.use_scope)?
                .ok_or(UnderstandingError::Persistence)?;
            if selected.contains(key) {
                moved.push(item)
            } else {
                remaining.push(item)
            }
        }
        let mut new = original.clone();
        new.episode.id = EntityId::new();
        new.revision = 1;
        new.observation_keys = selected.iter().cloned().collect();
        original.observation_keys.retain(|k| !selected.contains(k));
        original.revision += 1;
        for item in &mut moved {
            item.episode_id = new.episode.id;
            item.revision += 1;
        }
        rebuild_episode(&mut original, &remaining);
        rebuild_episode(&mut new, &moved);
        let mut inputs: Vec<_> = moved
            .iter()
            .chain(&remaining)
            .map(|o| o.input.clone())
            .collect();
        for i in &mut inputs {
            i.operation_id = command.operation_id;
            i.processing_epochs = command.processing_epochs.clone();
        }
        let live = || witness_ok() && inputs.iter().all(|i| self.live(i));
        if !live() {
            return Err(UnderstandingError::Unavailable);
        }
        let commit = SplitEpisodeCommit {
            original_episode: original.episode.id,
            new_episode: new.episode.id,
            moved_observations: command.selected_keys.clone(),
        };
        let history = json!({"input_hash":hash,"commit":commit});
        if let UseScope::RunOnly { run_id } = command.use_scope {
            if !live() {
                return Err(UnderstandingError::Unavailable);
            }
            let mut runs = self.runs.lock().map_err(failed)?;
            let state = runs
                .get_mut(&run_id)
                .ok_or(UnderstandingError::Unavailable)?;
            for item in moved {
                state.observations.insert(item.key.clone(), item);
            }
            state.summaries.remove(&original.episode.id);
            state.summaries.remove(&new.episode.id);
            for id in &new.episode.thread_ids {
                if let Some(t) = state.threads.get_mut(id) {
                    t.thread.episodes.push(new.episode.id);
                }
            }
            state.episodes.insert(original.episode.id, original);
            state.episodes.insert(new.episode.id, new);
            state.group_history.insert(command.operation_id, history);
            return Ok(commit);
        }
        let spec = CommandSpec {
            idempotency_key: format!("und:split:{}", command.operation_id),
            input_hash: hash,
            epochs: command.processing_epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if live(){Ok(())}else{Err(StorageError::Rejected("split_revoked".into()))},|tx|{
            save_episode(tx,&original)?;
            tx.execute("INSERT INTO und_episodes VALUES(?1,?2,?3,?4,?5)",rusqlite::params![new.episode.id.to_string(),new.track_key,new.start_ms,new.end_ms,encoded(&new).unwrap()])?;
            for item in &moved {
                let body=encoded(item).unwrap();tx.execute("UPDATE und_observations SET episode_id=?1,record_json=?2 WHERE observation_key=?3",[new.episode.id.to_string(),body.clone(),item.key.clone()])?;
                tx.execute("INSERT INTO und_observation_history VALUES(?1,?2,?3)",rusqlite::params![item.key,item.revision as i64,body])?;
            }
            for id in &new.episode.thread_ids{tx.execute("INSERT INTO und_thread_episodes VALUES(?1,?2)",[id.to_string(),new.episode.id.to_string()])?;}
            tx.execute("DELETE FROM und_summaries WHERE episode_id IN (?1,?2)",[original.episode.id.to_string(),new.episode.id.to_string()])?;
            tx.execute("INSERT INTO und_group_history VALUES(?1,?2)",[command.operation_id.to_string(),history.to_string()])?;
            tx.emit("work.group.split",json!({"original_episode":original.episode.id,"new_episode":new.episode.id,"observation_keys":command.selected_keys}))?;
            Ok(serde_json::to_value(&commit).unwrap())
        }).map_err(failed)?;
        Ok(commit)
    }
    pub fn end_run(&self, id: RunId) -> Result<bool, UnderstandingError> {
        Ok(self.runs.lock().map_err(failed)?.remove(&id).is_some())
    }
}
pub(crate) fn topic_key(binding: &TopicBinding) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(binding.project, binding.goal_id)).unwrap())
    )
}
fn rebuild_episode(e: &mut EpisodeRecord, members: &[ObservationRecord]) {
    e.episode.observations = members.iter().map(|o| o.input.evidence.clone()).collect();
    e.start_ms = members.iter().filter_map(|o| o.range_ms.map(|r| r.0)).min();
    e.end_ms = members.iter().filter_map(|o| o.range_ms.map(|r| r.1)).max();
    e.episode.summary_dependency = None;
    if members.is_empty() || members.iter().any(|m| m.range_ms.is_none()) {
        e.start_ms = None;
        e.end_ms = None;
        e.episode.occurred = OccurrenceTime::Unknown {
            reason: UnknownTimeReason::NotProvided,
        };
        if let [one] = members {
            e.episode.occurred = one.occurred.clone();
        }
        return;
    }
    let (Some(start), Some(end), Some(first)) = (e.start_ms, e.end_ms, members.first()) else {
        return;
    };
    let mark = match &first.occurred {
        OccurrenceTime::Known { at } => at,
        OccurrenceTime::Interval { range } => &range.start,
        _ => return,
    };
    let (Some(a), Some(b)) = (
        chrono::DateTime::from_timestamp_millis(start),
        chrono::DateTime::from_timestamp_millis(end),
    ) else {
        return;
    };
    let uncertainty = members
        .iter()
        .map(|o| match &o.occurred {
            OccurrenceTime::Known { at } => at.uncertainty_ms,
            OccurrenceTime::Interval { range } => {
                range.start.uncertainty_ms.max(range.end.uncertainty_ms)
            }
            _ => 0,
        })
        .max()
        .unwrap_or(0);
    let mut from = mark.clone();
    let mut to = mark.clone();
    from.utc = a;
    to.utc = b;
    from.uncertainty_ms = uncertainty;
    to.uncertainty_ms = uncertainty;
    e.episode.occurred = OccurrenceTime::Interval {
        range: TimeRange {
            start: from,
            end: to,
        },
    };
}
fn save_episode(
    tx: &memoweave_storage::TxContext<'_>,
    e: &EpisodeRecord,
) -> Result<(), StorageError> {
    tx.execute(
        "UPDATE und_episodes SET start_ms=?1,end_ms=?2,record_json=?3 WHERE episode_id=?4",
        rusqlite::params![
            e.start_ms,
            e.end_ms,
            serde_json::to_string(e).unwrap(),
            e.episode.id.to_string()
        ],
    )?;
    Ok(())
}
