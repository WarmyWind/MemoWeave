//! Import handoff to the same Core-owned understanding/proposal pipeline as capture.
//! This snapshot carries no permission and performs no task or memory writes.
use crate::*;
use memoweave_domain::{calendar::*, *};
use memoweave_policy::UseScope;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub enum ImportRelationship {
    NewMaterial,
    /// Same content can share a byte reference; it is not proof of one event.
    IdenticalCopy {
        prior: EvidenceRef,
    },
    /// Core selected a prior version. Its confirmed fields remain authoritative
    /// until the ordinary proposal/review path accepts a change.
    VersionNeedsReview {
        prior: EvidenceRef,
    },
}

#[derive(Debug, Clone)]
pub struct ImportIntentRequest {
    pub primary: EvidenceRef,
    pub prior: Option<EvidenceRef>,
    pub use_scope: UseScope,
    pub epochs: Epochs,
}

/// Core binds the current project, explicit prior-version choice and epochs.
/// A filename, model response or deserialized plan cannot make that decision.
pub type ImportIntentGate = Arc<dyn Fn(&ImportIntentRequest) -> bool + Send + Sync>;

#[derive(Debug, Clone)]
pub struct PreparedImport {
    request: ImportIntentRequest,
    source: SourceRecord,
    prior_record: Option<SourceRecord>,
    relationship: ImportRelationship,
}
impl PreparedImport {
    pub fn request(&self) -> &ImportIntentRequest {
        &self.request
    }
    pub fn source(&self) -> &SourceRecord {
        &self.source
    }
    pub fn relationship(&self) -> &ImportRelationship {
        &self.relationship
    }
    /// A template's dated examples never become the next run's fixed values.
    /// The caller asks for the missing current parameter through normal review.
    pub fn resolve_deadline(&self, expression: &str) -> CalendarResolution {
        if self.source.purpose == ImportPurpose::Template {
            return CalendarResolution::Unknown {
                reason: "template_requires_current_parameter".into(),
            };
        }
        let timezone = match &self.source.time.occurred {
            OccurrenceTime::Known { at } => &at.original_timezone,
            OccurrenceTime::Interval { range } => &range.start.original_timezone,
            _ => &self.source.time.captured_at.original_timezone,
        };
        resolve_calendar(expression, &self.source.time.occurred, timezone)
    }
    pub fn requires_version_review(&self) -> bool {
        matches!(
            self.relationship,
            ImportRelationship::VersionNeedsReview { .. }
        )
    }
}

pub struct ImportIntentRouter {
    sources: Arc<SourceStore>,
    gate: ImportIntentGate,
}
impl ImportIntentRouter {
    pub fn new(sources: Arc<SourceStore>, gate: ImportIntentGate) -> Self {
        Self { sources, gate }
    }
    fn checked(
        &self,
        request: &ImportIntentRequest,
        reference: &EvidenceRef,
    ) -> Result<SourceRecord, IngestionError> {
        let resolved = self.sources.resolve(reference, &request.use_scope)?;
        let record = self
            .sources
            .current(&reference.source, &request.use_scope)?;
        if reference.source_revision != resolved.current_revision
            || reference.source_revision != record.revision
            || !matches!(
                record.kind,
                SourceKind::ImportedDocument
                    | SourceKind::ImportedAudio
                    | SourceKind::ImportedImage
            )
            || !matches!(
                record.processing,
                ProcessingState::Parsed
                    | ProcessingState::PartiallyParsed
                    | ProcessingState::MemoryPending
                    | ProcessingState::Understood
            )
        {
            return Err(IngestionError::Invalid);
        }
        Ok(record)
    }
    pub fn prepare(&self, request: ImportIntentRequest) -> Result<PreparedImport, IngestionError> {
        if request.epochs.validate().is_err() || !(self.gate)(&request) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        if request
            .prior
            .as_ref()
            .is_some_and(|p| p.source == request.primary.source)
        {
            return Err(IngestionError::Invalid);
        }
        let source = self.checked(&request, &request.primary)?;
        let prior_record = request
            .prior
            .as_ref()
            .map(|p| self.checked(&request, p))
            .transpose()?;
        let relationship = match (&request.prior, &prior_record) {
            (Some(prior), Some(previous)) if previous.content_sha256 == source.content_sha256 => {
                ImportRelationship::IdenticalCopy {
                    prior: prior.clone(),
                }
            }
            (Some(prior), Some(_)) => ImportRelationship::VersionNeedsReview {
                prior: prior.clone(),
            },
            _ => ImportRelationship::NewMaterial,
        };
        let prepared = PreparedImport {
            request,
            source,
            prior_record,
            relationship,
        };
        self.revalidate(&prepared)?;
        Ok(prepared)
    }
    /// Invoke immediately before using the ordinary association/proposal ports.
    /// Each consumer still checks its own grant, current revision and commit CAS.
    pub fn revalidate(&self, prepared: &PreparedImport) -> Result<(), IngestionError> {
        let request = &prepared.request;
        if !(self.gate)(request) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let same = |current: &SourceRecord, frozen: &SourceRecord| {
            current.revision == frozen.revision
                && current.purpose == frozen.purpose
                && current.use_scope == frozen.use_scope
                && current.time == frozen.time
                && current.content_sha256 == frozen.content_sha256
                && current.epochs == frozen.epochs
        };
        if !same(&self.checked(request, &request.primary)?, &prepared.source) {
            return Err(IngestionError::Invalid);
        }
        if let (Some(reference), Some(previous)) = (&request.prior, &prepared.prior_record)
            && !same(&self.checked(request, reference)?, previous)
        {
            return Err(IngestionError::Invalid);
        }
        Ok(())
    }
}
