//! Per-item retry plan. This checkpoint is data, never a permission or lease.
use crate::{importers::*, *};
use memoweave_domain::{RevisionRef, SourceRef};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BatchItemState {
    Pending,
    Failed {
        code: String,
    },
    Succeeded {
        revision: RevisionRef,
        partial: bool,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchItem {
    pub key: String,
    pub source: SourceRecord,
    pub format: ImportFormat,
    pub attempts: u32,
    pub replaced_sources: Vec<SourceRef>,
    pub state: BatchItemState,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportBatch {
    items: Vec<BatchItem>,
}
impl ImportBatch {
    pub fn new(inputs: Vec<(String, SourceRecord, ImportFormat)>) -> Result<Self, ImportError> {
        if inputs.is_empty() || inputs.len() > 1000 {
            return Err(ImportError::Invalid);
        }
        let mut keys = std::collections::BTreeSet::new();
        let mut sources = std::collections::BTreeSet::new();
        let mut items = vec![];
        for (key, source, format) in inputs {
            source.validate().map_err(|_| ImportError::Invalid)?;
            if key.is_empty()
                || key.len() > 64
                || !keys.insert(key.clone())
                || !sources.insert(source.source.idempotency_key())
                || source.kind != format.source_kind()
            {
                return Err(ImportError::Invalid);
            }
            items.push(BatchItem {
                key,
                source,
                format,
                attempts: 0,
                replaced_sources: vec![],
                state: BatchItemState::Pending,
            });
        }
        Ok(Self { items })
    }
    pub fn items(&self) -> &[BatchItem] {
        &self.items
    }
    /// A repaired file has a new immutable source. Successful siblings are never retried.
    pub fn retry_failed(
        &mut self,
        key: &str,
        repaired: Option<SourceRecord>,
    ) -> Result<(), ImportError> {
        let item = self
            .items
            .iter_mut()
            .find(|i| i.key == key)
            .ok_or(ImportError::Invalid)?;
        if !matches!(item.state, BatchItemState::Failed { .. }) {
            return Err(ImportError::Invalid);
        }
        if let Some(source) = repaired {
            source.validate().map_err(|_| ImportError::Invalid)?;
            if source.kind != item.format.source_kind()
                || source.source == item.source.source
                || source.content_sha256 == item.source.content_sha256
            {
                return Err(ImportError::Invalid);
            }
            item.replaced_sources.push(item.source.source.clone());
            item.source = source;
        }
        item.state = BatchItemState::Pending;
        Ok(())
    }
    pub fn execute_pending(
        &mut self,
        sources: &SourceStore,
        parse: impl Fn(&BatchItem, &SourceRecord, &[u8]) -> Result<ImportResult, ImportError>,
        gate: &ImportCommitGate,
    ) {
        for item in &mut self.items {
            if item.state != BatchItemState::Pending {
                continue;
            }
            item.attempts = item.attempts.saturating_add(1);
            let attempt = (|| {
                let current = sources
                    .current(&item.source.source, &item.source.use_scope)
                    .map_err(|_| ImportError::Revoked)?;
                if current.content_sha256 != item.source.content_sha256 {
                    return Err(ImportError::Invalid);
                }
                let raw = zeroize::Zeroizing::new(
                    sources
                        .raw_bytes(&current.source, &current.use_scope)
                        .map_err(|_| ImportError::Revoked)?,
                );
                let parsed = parse(item, &current, &raw)?;
                let result = publish_import(sources, &current, &parsed, gate)?;
                Ok((result.revision, !parsed.gaps.is_empty()))
            })();
            item.state = match attempt {
                Ok((revision, partial)) => BatchItemState::Succeeded { revision, partial },
                Err(error) => BatchItemState::Failed {
                    code: match error {
                        ImportError::NotReady => "runtime_unavailable",
                        ImportError::Invalid => "invalid_input",
                        ImportError::Revoked => "cancelled_or_revoked",
                        ImportError::Timeout => "timeout",
                        ImportError::ParseFailed(_) => "parse_failed",
                    }
                    .into(),
                },
            };
        }
    }
}
