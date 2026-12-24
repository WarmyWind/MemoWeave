//! A fully validated native input snapshot remains immutable at its exact
//! source revisions. Commit guards recheck metadata and egress, not every body.
//! This is never a model/IPC-constructible permission or a time-based cache.
use crate::{desktop_llm::DesktopLlm, profile::LocalProfile};
use memoweave_agent_host::ToolError;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::UseScope;
use std::sync::Arc;

struct SourceInput {
    reference: EvidenceRef,
    scope: UseScope,
    availability: Availability,
    cloud: bool,
}
fn role(reference: &EvidenceRef) -> u8 {
    match &reference.locator {
        EvidenceLocator::Audio { .. } => 0,
        EvidenceLocator::Screen { .. } => 1,
        EvidenceLocator::Text {
            unit: DocumentUnit::TranscriptSegment { .. },
            ..
        } => 2,
        _ => 3,
    }
}
pub(crate) struct CopySourceGuard {
    profile: Arc<LocalProfile>,
    llm: Arc<DesktopLlm>,
    sources: Arc<SourceStore>,
    epochs: Epochs,
    model_revision: u64,
    authentication: String,
    inputs: Vec<SourceInput>,
}
fn availability<'a>(record: &'a SourceRecord, reference: &EvidenceRef) -> &'a Availability {
    match &reference.locator {
        EvidenceLocator::Audio { .. } => &record.availability.raw,
        EvidenceLocator::Screen { .. } => &record.availability.image,
        EvidenceLocator::Text {
            unit: DocumentUnit::TranscriptSegment { .. },
            ..
        } => &record.availability.transcript,
        _ => &record.availability.excerpt,
    }
}
impl CopySourceGuard {
    pub fn capture(
        profile: Arc<LocalProfile>,
        llm: Arc<DesktopLlm>,
        sources: Arc<SourceStore>,
        references: &[(EvidenceRef, UseScope)],
        owned_copies: &[SourceRef],
        epochs: Epochs,
    ) -> Result<Self, ToolError> {
        let mut inputs: Vec<SourceInput> = vec![];
        let mut checked = Vec::new();
        for (reference, scope) in references {
            if checked.contains(&(reference, scope)) {
                continue;
            }
            checked.push((reference, scope));
            // Keep every provenance input, including corrections and parent
            // scopes. This uses the same bounded traversal as model egress.
            for input in sources
                .evidence_inputs(reference, scope, 63)
                .map_err(|_| ToolError::Stale)?
            {
                let record = sources
                    .current(&input.reference.source, &input.stored_scope)
                    .map_err(|_| ToolError::Stale)?;
                if record.revision != input.reference.source_revision {
                    return Err(ToolError::Stale);
                }
                let cloud = matches!(input.stored_scope, UseScope::LongTerm)
                    && !owned_copies.contains(&record.source);
                let status = availability(&record, &input.reference).clone();
                if matches!(status, Availability::Unavailable { .. }) {
                    return Err(ToolError::Stale);
                }
                if !inputs.iter().any(|old| {
                    old.reference.source == input.reference.source
                        && old.scope == input.stored_scope
                        && role(&old.reference) == role(&input.reference)
                }) {
                    inputs.push(SourceInput {
                        reference: input.reference,
                        scope: input.stored_scope,
                        availability: status,
                        cloud,
                    });
                }
            }
        }
        let model_revision = llm.snapshot().map_err(|_| ToolError::Stale)?.0.revision;
        let authentication = llm.authentication_stamp().map_err(|_| ToolError::Stale)?;
        let guard = Self {
            profile,
            llm,
            sources,
            epochs,
            model_revision,
            authentication,
            inputs,
        };
        if !guard.current() {
            return Err(ToolError::Stale);
        }
        Ok(guard)
    }
    pub fn current(&self) -> bool {
        self.profile
            .policy()
            .cache_stamp()
            .is_ok_and(|s| s.epochs == self.epochs)
            && self
                .llm
                .snapshot()
                .is_ok_and(|s| s.0.revision == self.model_revision)
            && self
                .llm
                .authentication_stamp()
                .is_ok_and(|a| a == self.authentication)
            && self.inputs.iter().all(|input| {
                self.sources
                    .current(&input.reference.source, &input.scope)
                    .is_ok_and(|r| {
                        r.revision == input.reference.source_revision
                            && availability(&r, &input.reference) == &input.availability
                            && (!input.cloud
                                || crate::desktop_pi::source_egress(&self.profile, &self.llm, &r))
                    })
            })
    }
}
