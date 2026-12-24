//! Metadata-only preview. No names, quotes, transcript or report text in plans.
use crate::*;
use memoweave_domain::{ports::LifecycleArtifacts, *};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LifecycleSelector {
    OriginalBinary { sources: Vec<SourceRef> },
    OneSource { source: SourceRef },
    ForgetEvent { event_id: EntityId },
    ForgetObservation { episode_id: EntityId },
    RevokeMemory { sources: Vec<SourceRef> },
    Export { sources: Vec<SourceRef> },
}
impl LifecycleSelector {
    pub(crate) fn closes_canonical_groups(&self) -> bool {
        matches!(self, Self::ForgetEvent { .. } | Self::ForgetObservation { .. })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceMembership {
    pub source: SourceRef,
    #[serde(default)]
    pub use_scope: Option<memoweave_policy::UseScope>,
    pub canonical_group: String,
    pub event_ids: Vec<EntityId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CopyKind {
    PrimaryManaged,
    PairedDevice { device_id: DeviceId, online: bool },
    ManagedBackup,
    IndependentExport,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CopyRecord {
    pub id: RunId,
    pub kind: CopyKind,
    pub sources: Vec<SourceRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScopeInventory {
    pub revision: u64,
    pub epochs: Epochs,
    pub sources: Vec<SourceMembership>,
    pub copies: Vec<CopyRecord>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CopyDisposition {
    PendingLocalCleanup,
    PendingDeviceAcknowledgement,
    PendingBackupRewriteOrInvalidation,
    OutsideManagedBoundary,
    ReadOnlyExport,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CopyImpact {
    pub copy_id: RunId,
    pub disposition: CopyDisposition,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LifecyclePreview {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub operation_id: RunId,
    pub selector: LifecycleSelector,
    pub inventory_revision: u64,
    pub epochs: Epochs,
    pub targets: Vec<SourceRef>,
    pub artifacts: LifecycleArtifacts,
    pub copies: Vec<CopyImpact>,
}

pub(crate) fn valid_canonical_group(group: &str) -> bool {
    !group.is_empty()
        && group.len() <= 256
        && group.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b':' | b'/' | b'.' | b'_' | b'-')
        })
}

impl ScopeInventory {
    pub fn preview(
        &self,
        operation_id: RunId,
        selector: LifecycleSelector,
    ) -> Result<LifecyclePreview, LifecycleError> {
        if self.revision == 0
            || self.revision > MAX_WIRE_INTEGER
            || self.epochs.validate().is_err()
            || self.sources.len() > 1000000
            || self.copies.len() > 10000
        {
            return Err(LifecycleError::Invalid);
        }
        let mut sources = BTreeMap::new();
        for s in &self.sources {
            if s.source.validate().is_err()
                || !valid_canonical_group(&s.canonical_group)
                || s.event_ids.len() > 4096
                || sources.insert(s.source.idempotency_key(), s).is_some()
            {
                return Err(LifecycleError::Invalid);
            }
        }
        let (selected, artifacts) = match &selector {
            LifecycleSelector::OriginalBinary { sources } => {
                (sources.clone(), LifecycleArtifacts::BinaryOnly)
            }
            LifecycleSelector::OneSource { source } => {
                (vec![source.clone()], LifecycleArtifacts::AllArtifacts)
            }
            LifecycleSelector::RevokeMemory { sources } | LifecycleSelector::Export { sources } => {
                (sources.clone(), LifecycleArtifacts::AllArtifacts)
            }
            LifecycleSelector::ForgetEvent { event_id: record_id }
            | LifecycleSelector::ForgetObservation { episode_id: record_id } => {
                let groups: BTreeSet<_> = self
                    .sources
                    .iter()
                    .filter(|s| s.event_ids.contains(record_id))
                    .map(|s| s.canonical_group.clone())
                    .collect();
                (
                    self.sources
                        .iter()
                        .filter(|s| groups.contains(&s.canonical_group))
                        .map(|s| s.source.clone())
                        .collect(),
                    LifecycleArtifacts::AllArtifacts,
                )
            }
        };
        if selected.is_empty()
            || selected.len() > 10000
            || selected
                .iter()
                .any(|s| !sources.contains_key(&s.idempotency_key()))
        {
            return Err(LifecycleError::Invalid);
        }
        let unique: BTreeSet<_> = selected.iter().map(SourceRef::idempotency_key).collect();
        if unique.len() != selected.len() {
            return Err(LifecycleError::Invalid);
        }
        let mut targets = selected;
        targets.sort_by_key(SourceRef::idempotency_key);
        let export = matches!(selector, LifecycleSelector::Export { .. });
        let mut seen = BTreeSet::new();
        let mut copies = vec![];
        for c in &self.copies {
            if !seen.insert(c.id) || c.sources.len() > 1000000 {
                return Err(LifecycleError::Invalid);
            }
            if c.sources
                .iter()
                .any(|s| unique.contains(&s.idempotency_key()))
            {
                copies.push(CopyImpact {
                    copy_id: c.id,
                    disposition: if export {
                        CopyDisposition::ReadOnlyExport
                    } else {
                        match &c.kind {
                            CopyKind::IndependentExport => CopyDisposition::OutsideManagedBoundary,
                            CopyKind::PairedDevice { .. } => {
                                CopyDisposition::PendingDeviceAcknowledgement
                            }
                            CopyKind::ManagedBackup => {
                                CopyDisposition::PendingBackupRewriteOrInvalidation
                            }
                            CopyKind::PrimaryManaged => CopyDisposition::PendingLocalCleanup,
                        }
                    },
                });
            }
        }
        Ok(LifecyclePreview {
            schema_version: 1,
            operation_id,
            selector,
            inventory_revision: self.revision,
            epochs: self.epochs.clone(),
            targets,
            artifacts,
            copies,
        })
    }
    pub fn check_preview(&self, preview: &LifecyclePreview) -> Result<(), LifecycleError> {
        if self.revision != preview.inventory_revision || self.epochs != preview.epochs {
            return Err(LifecycleError::Stale);
        }
        let current = self.preview(preview.operation_id, preview.selector.clone())?;
        if serde_json::to_vec(&current).ok() != serde_json::to_vec(preview).ok() {
            return Err(LifecycleError::Stale);
        }
        Ok(())
    }
}
