//! Current native import/MEM queue evidence; metadata never grants source access.
use crate::{
    desktop_import_memory::DesktopImportMemory, desktop_imports::DesktopImports,
    desktop_llm::DesktopLlm, profile::LocalProfile,
};
use memoweave_desktop::{UiError, error};
use memoweave_domain::*;
use memoweave_ingestion::{SourceStore, batch_jobs::*, import_selection::BatchFileSelection};
use memoweave_policy::{Channel, DataRoute, Resource, ScopeQuery, Stage, UseScope};
pub(crate) use memoweave_retrieval::related_content::ProcessingKey;
use memoweave_retrieval::related_content::ProcessingState;
use memoweave_retrieval::{QuerySpec, related_content::RelatedContentReader};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
};

fn failed() -> UiError {
    error(
        "processing_scope_changed",
        "相关资料的处理状态或权限已变化，请刷新后继续。",
    )
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ProcessingItem {
    pub key: ProcessingKey,
    pub source: SourceRef,
    pub label: String,
    pub metadata_sha256: String,
    pub source_revision: Option<RevisionRef>,
    pub state: String,
    pub phase: String,
    pub pending: bool,
    pub ready: bool,
    pub can_wait: bool,
    #[serde(skip)]
    pub resource: Resource,
    #[serde(skip)]
    pub binding_query: Option<Arc<QuerySpec>>,
}
pub(crate) struct ProcessingCandidates {
    pub items: Vec<ProcessingItem>,
    pub truncated: bool,
}
pub(crate) struct ProcessingImports {
    profile: Arc<LocalProfile>,
    llm: Arc<DesktopLlm>,
    imports: Arc<DesktopImports>,
    sources: Arc<SourceStore>,
    memory: Weak<DesktopImportMemory>,
    related: Arc<RelatedContentReader>,
}
impl ProcessingImports {
    pub fn snapshot(
        &self,
        query: &QuerySpec,
        items: &[ProcessingItem],
        incomplete: bool,
    ) -> Result<memoweave_retrieval::related_content::RelatedSnapshot, UiError> {
        let processing = items
            .iter()
            .map(|i| {
                Ok(memoweave_retrieval::related_content::ProcessingEvidence {
                    key: i.key.clone(),
                    source: i.source.clone(),
                    source_revision: i.source_revision.clone(),
                    state: serde_json::from_value(serde_json::json!(i.state))
                        .map_err(|_| failed())?,
                    phase: i.phase.clone(),
                })
            })
            .collect::<Result<Vec<_>, UiError>>()?;
        self.related
            .snapshot(query, &[], &[], &processing, incomplete)
            .map_err(|_| failed())
    }
    pub fn new(
        profile: Arc<LocalProfile>,
        llm: Arc<DesktopLlm>,
        imports: Arc<DesktopImports>,
        sources: Arc<SourceStore>,
        memory: Weak<DesktopImportMemory>,
        related: Arc<RelatedContentReader>,
    ) -> Arc<Self> {
        Arc::new(Self {
            profile,
            llm,
            imports,
            sources,
            memory,
            related,
        })
    }
    fn resource(source: &SourceRef, metadata: &BatchFileSelection) -> Resource {
        Resource {
            channel: match metadata.format.as_str() {
                "wav" | "mp3" | "flac" | "ogg_opus" => Channel::ImportedAudio,
                "png" | "jpeg" => Channel::ImportedImage,
                _ => Channel::File,
            },
            id: format!("root-import-{}", source.stream_id),
        }
    }
    pub fn authorized(&self, item: &ProcessingItem, external: bool) -> bool {
        let Ok(stamp) = self.profile.policy().cache_stamp() else {
            return false;
        };
        self.profile.memory_allowed(Stage::QueryDisplay)
            && self
                .profile
                .policy()
                .decide(
                    &ScopeQuery {
                        stage: Stage::QueryDisplay,
                        resource: item.resource.clone(),
                        purpose: "work_memory".into(),
                        use_scope: UseScope::LongTerm,
                        route: DataRoute::LocalProcess,
                        epochs: stamp.epochs.clone(),
                    },
                    chrono::Utc::now(),
                )
                .is_ok_and(|d| d.allowed)
            && (!external
                || crate::desktop_pi::resource_egress(&self.profile, &self.llm, &item.resource))
            && self.profile.policy().cache_is_current(&stamp)
    }
    fn collect(
        &self,
        keys: Option<&BTreeSet<ProcessingKey>>,
    ) -> Result<Vec<ProcessingItem>, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Ok(vec![]);
        }
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        let expected_memory = crate::import_memory_policy::allowed(&self.profile, &self.llm);
        let batches = if let Some(keys) = keys {
            keys.iter()
                .map(|k| k.batch)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        } else {
            self.imports
                .batches()?
                .into_iter()
                .map(|b| b.id)
                .collect::<Vec<_>>()
        };
        let mut output = vec![];
        for id in batches {
            let batch = self.imports.batch(id)?;
            let memory = if expected_memory {
                self.memory
                    .upgrade()
                    .ok_or_else(failed)?
                    .processing_rows(id)?
            } else {
                vec![]
            };
            for item in batch.items {
                let key = ProcessingKey {
                    batch: id,
                    item: item.id,
                };
                if keys.is_some_and(|k| !k.contains(&key)) {
                    continue;
                }
                let Some(metadata) = item.metadata else {
                    continue;
                };
                let resource = Self::resource(&item.source, &metadata);
                let digest = format!(
                    "{:x}",
                    Sha256::digest(
                        serde_json::to_vec(&(&item.source, &metadata)).map_err(|_| failed())?
                    )
                );
                let memory_state = memory
                    .iter()
                    .find(|r| {
                        r.item == item.id
                            && item
                                .result
                                .as_ref()
                                .is_some_and(|v| v.revision == r.source_revision)
                    })
                    .map(|r| r.state);
                let (status, phase) = ProcessingState::from_native(
                    item.state,
                    batch.cancelled,
                    expected_memory,
                    memory_state,
                );
                let state = serde_json::to_value(status)
                    .map_err(|_| failed())?
                    .as_str()
                    .ok_or_else(failed)?
                    .to_string();
                let mut value = ProcessingItem {
                    key,
                    source: item.source.clone(),
                    label: metadata.name,
                    metadata_sha256: digest,
                    source_revision: item.result.as_ref().map(|r| r.revision.clone()),
                    state,
                    phase: phase.into(),
                    pending: status.pending(),
                    ready: status.ready(),
                    can_wait: status.can_wait(),
                    resource,
                    binding_query: None,
                };
                // Awaiting bytes is a real admitted intent. Every later phase
                // additionally needs the actual source to remain readable.
                if item.state != BatchItemState::AwaitingBytes
                    && item.state != BatchItemState::MissingInput
                {
                    let source = self.sources.current(&item.source, &UseScope::LongTerm);
                    if source.is_err() && keys.is_none() {
                        continue;
                    }
                    if !source.is_ok_and(|s| {
                        value
                            .source_revision
                            .as_ref()
                            .is_none_or(|r| *r == s.revision)
                    }) {
                        value.state = "unavailable".into();
                        value.pending = false;
                        value.ready = false;
                        value.can_wait = false;
                    }
                }
                output.push(value);
            }
        }
        if !self.profile.policy().cache_is_current(&stamp) {
            return Err(failed());
        }
        Ok(output)
    }
    pub fn candidates(
        &self,
        question: &str,
        referenced: &[SourceRef],
        scope: &QuerySpec,
    ) -> Result<ProcessingCandidates, UiError> {
        let mut all = self
            .collect(None)?
            .into_iter()
            .filter(|i| !i.ready || referenced.contains(&i.source))
            .collect::<Vec<_>>();
        let mut scope_truncated = false;
        if scope.project_hint.is_some() {
            let (known, truncated) = self
                .related
                .sources_in_scope(scope, None)
                .map_err(|_| failed())?;
            scope_truncated = truncated;
            all.retain(|i| known.contains(&i.source));
            let binding = Arc::new(scope.clone());
            for item in &mut all {
                item.binding_query = Some(binding.clone())
            }
        }
        let query = normalized(question);
        all.sort_by_key(|i| {
            let name = normalized(i.label.rsplit('.').nth(1).unwrap_or(&i.label));
            let known = referenced.contains(&i.source);
            let score = if known {
                100000
            } else if name.chars().count() >= 4 && query.contains(&name) {
                10000
            } else {
                query.chars().filter(|c| name.contains(*c)).count().min(100)
            };
            (std::cmp::Reverse(score), i.key.clone())
        });
        let mut items = vec![];
        let mut truncated = scope_truncated;
        for item in all {
            if !self.authorized(&item, true) {
                continue;
            }
            if items.len() == 32 {
                truncated = true;
                break;
            }
            items.push(item);
        }
        Ok(ProcessingCandidates { truncated, items })
    }
    pub fn refresh(&self, previous: &[ProcessingItem]) -> Result<Vec<ProcessingItem>, UiError> {
        let mut bindings = BTreeMap::new();
        for item in previous {
            if let Some(query) = &item.binding_query
                && let Some(project) = query.project_hint
                && !bindings.contains_key(&project)
            {
                bindings.insert(
                    project,
                    self.related
                        .sources_in_scope(query, None)
                        .map_err(|_| failed())?
                        .0,
                );
            }
        }
        let keys = previous.iter().map(|i| i.key.clone()).collect();
        let found = self
            .collect(Some(&keys))?
            .into_iter()
            .map(|i| (i.key.clone(), i))
            .collect::<BTreeMap<_, _>>();
        previous
            .iter()
            .map(|old| {
                let now = found.get(&old.key).ok_or_else(failed)?;
                if let Some(query) = &old.binding_query
                    && let Some(project) = query.project_hint
                    && !bindings
                        .get(&project)
                        .is_some_and(|s| s.contains(&old.source))
                {
                    return Err(failed());
                }
                if now.state == "unavailable"
                    || now.metadata_sha256 != old.metadata_sha256
                    || old
                        .source_revision
                        .as_ref()
                        .is_some_and(|r| now.source_revision.as_ref() != Some(r))
                    || !self.authorized(now, true)
                {
                    return Err(failed());
                }
                let mut current = now.clone();
                current.binding_query = old.binding_query.clone();
                Ok(current)
            })
            .collect()
    }
}
fn normalized(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}
