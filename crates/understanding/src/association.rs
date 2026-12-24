//! Entity references come from the permitted catalog, never UUIDs invented by a model.
use crate::*;
use memoweave_domain::{EntityId, RevisionRef};
use memoweave_ingestion::EvidenceRef;
use memoweave_memory::{EntityKind, EntityRevision, MemoryRepository};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityResolution {
    pub selected: Option<EntityId>,
    pub candidates: Vec<EntityId>,
    pub literal: Option<String>,
    pub basis: String,
}
impl EntityResolution {
    pub fn unknown(reason: &str) -> Self {
        Self {
            selected: None,
            candidates: vec![],
            literal: None,
            basis: reason.into(),
        }
    }
}

/// A visible title is an observation, never a filesystem capability. The Core
/// supplies permitted, versioned objects; this module neither accepts paths nor
/// opens files. The selected object still needs a fresh grant at the read port.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileObjectCandidate {
    pub object: EntityId,
    pub revision: RevisionRef,
    pub display_name: String,
    pub evidence: Vec<EvidenceRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileObjectResolution {
    pub visible_label: String,
    pub visible_evidence: EvidenceRef,
    pub candidates: Vec<FileObjectCandidate>,
    pub selected: Option<EntityId>,
    pub reason: String,
}
pub fn resolve_file_object(
    label: &str,
    visible_evidence: EvidenceRef,
    permitted: &[FileObjectCandidate],
    explicit_binding: Option<(EntityId, RevisionRef)>,
) -> Result<FileObjectResolution, UnderstandingError> {
    if label.len() > 2048 || permitted.len() > 128 {
        return Err(UnderstandingError::Invalid);
    }
    let mut candidates = vec![];
    for file in permitted {
        if file.evidence.is_empty()
            || file.revision.number == 0
            || file.revision.entity_id != file.object
        {
            return Err(UnderstandingError::Invalid);
        }
        if (file.display_name.eq_ignore_ascii_case(label)
            || explicit_binding
                .as_ref()
                .is_some_and(|(id, rev)| *id == file.object && *rev == file.revision))
            && !candidates.iter().any(|c: &FileObjectCandidate| {
                c.object == file.object && c.revision == file.revision
            })
        {
            candidates.push(file.clone());
        }
    }
    // Even a single matching filename cannot establish identity/version.
    let selected = explicit_binding.and_then(|(id, revision)| {
        candidates
            .iter()
            .find(|f| f.object == id && f.revision == revision)
            .map(|f| f.object)
    });
    Ok(FileObjectResolution {
        visible_label: label.into(),
        visible_evidence,
        candidates,
        selected,
        reason: if selected.is_some() {
            "core_verified_exact_object_and_revision"
        } else {
            "visible_label_does_not_authorize_file_read"
        }
        .into(),
    })
}
pub struct CatalogSnapshot {
    pub entries: Vec<EntityRevision>,
}
impl CatalogSnapshot {
    pub fn read(memory: &MemoryRepository, ids: &[EntityId]) -> Result<Self, UnderstandingError> {
        if ids.len() > 512 {
            return Err(UnderstandingError::Invalid);
        }
        let mut entries = vec![];
        let mut seen = BTreeSet::new();
        for id in ids {
            let entity = memory
                .resolve_entity(*id)
                .map_err(|_| UnderstandingError::Unavailable)?;
            if seen.insert(entity.entity.id) {
                entries.push(entity);
            }
        }
        Ok(Self { entries })
    }
    pub fn revisions(&self) -> Vec<RevisionRef> {
        self.entries.iter().map(|e| e.revision.clone()).collect()
    }
    pub fn still_current(&self, memory: &MemoryRepository) -> bool {
        self.entries.iter().all(|e| {
            memory
                .resolve_entity(e.entity.id)
                .is_ok_and(|r| r.revision == e.revision)
        })
    }
    pub fn literal(
        &self,
        name: &str,
        kind: EntityKind,
        project: Option<EntityId>,
    ) -> EntityResolution {
        let mut candidates = vec![];
        for entry in &self.entries {
            let e = &entry.entity;
            if e.kind == kind
                && (project.is_none() || e.scope_project.is_none_or(|p| Some(p) == project))
                && std::iter::once(&e.name)
                    .chain(&e.aliases)
                    .any(|n| n.eq_ignore_ascii_case(name))
            {
                candidates.push(e.id);
            }
        }
        candidates.sort();
        candidates.dedup();
        EntityResolution {
            selected: if candidates.len() == 1 {
                Some(candidates[0])
            } else {
                None
            },
            candidates,
            literal: Some(name.into()),
            basis: "literal_catalog_match".into(),
        }
    }
    pub fn names_in(&self, text: &str, kind: EntityKind) -> Vec<String> {
        let mut names = vec![];
        for entry in &self.entries {
            if entry.entity.kind != kind {
                continue;
            }
            for name in std::iter::once(&entry.entity.name).chain(&entry.entity.aliases) {
                if !name.is_empty() && text.contains(name) && !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        names.sort_by_key(|n| std::cmp::Reverse(n.len()));
        names
    }
    pub fn project(
        &self,
        text: &str,
        preferred_quote: &str,
        current: Option<EntityId>,
    ) -> EntityResolution {
        let names = self.names_in(
            if !preferred_quote.is_empty() && text.contains(preferred_quote) {
                preferred_quote
            } else {
                text
            },
            EntityKind::Project,
        );
        let mut candidates = vec![];
        let mut literal = None;
        for name in names {
            // The later positive alternative can supersede an explicit negative name.
            let denied = text.match_indices(&name).all(|(at, _)| {
                text[..at].ends_with("不是")
                    || text[..at].ends_with("而非")
                    || text[..at].ends_with("不属于")
            });
            if denied {
                continue;
            }
            let found = self.literal(&name, EntityKind::Project, None);
            candidates.extend(found.candidates);
            literal = Some(name);
        }
        candidates.sort();
        candidates.dedup();
        if candidates.is_empty() {
            return EntityResolution {
                selected: current,
                candidates: current.into_iter().collect(),
                literal: None,
                basis: if current.is_some() {
                    "core_bound_current_project"
                } else {
                    "project_unknown"
                }
                .into(),
            };
        }
        EntityResolution {
            selected: if candidates.len() == 1 {
                Some(candidates[0])
            } else {
                None
            },
            candidates,
            literal,
            basis: "literal_project_evidence".into(),
        }
    }
    pub fn person(
        &self,
        raw: &str,
        speaker: Option<EntityId>,
        listener: Option<EntityId>,
        project: Option<EntityId>,
    ) -> EntityResolution {
        let selected = match raw {
            "你" | "您" => listener,
            "我" | "本人" => speaker,
            _ => None,
        };
        if matches!(raw, "你" | "您" | "我" | "本人") {
            return EntityResolution {
                selected,
                candidates: selected.into_iter().collect(),
                literal: Some(raw.into()),
                basis: "core_bound_conversation_role".into(),
            };
        }
        self.literal(raw, EntityKind::Person, project)
    }
}
