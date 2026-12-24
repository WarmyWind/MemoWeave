//! Native immutable input structure, never a cached permission verdict.
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::UseScope;

#[derive(Clone)]
struct Input {
    reference: EvidenceRef,
    scope: UseScope,
    sha256: String,
    kind: SourceKind,
    availability: Availability,
}
#[derive(Clone)]
pub(crate) struct SavedCopyInputs(Vec<Input>);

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
impl SavedCopyInputs {
    pub fn capture(
        sources: &SourceStore,
        dependencies: &[EvidenceRef],
        scope: &UseScope,
    ) -> Option<Self> {
        let mut inputs: Vec<Input> = vec![];
        for reference in dependencies {
            for input in sources.evidence_inputs(reference, scope, 63).ok()? {
                let record = sources
                    .current(&input.reference.source, &input.stored_scope)
                    .ok()?;
                if record.revision != input.reference.source_revision {
                    return None;
                }
                let status = availability(&record, &input.reference).clone();
                if matches!(status, Availability::Unavailable { .. }) {
                    return None;
                }
                if inputs.iter().any(|old| {
                    old.reference.source == input.reference.source
                        && old.scope == input.stored_scope
                        && role(&old.reference) == role(&input.reference)
                }) {
                    continue;
                }
                if inputs.len() >= 63 {
                    return None;
                }
                inputs.push(Input {
                    reference: input.reference,
                    scope: input.stored_scope,
                    sha256: record.content_sha256,
                    kind: record.kind,
                    availability: status,
                });
            }
        }
        (!inputs.is_empty()).then_some(Self(inputs))
    }
    pub fn current(
        &self,
        sources: &SourceStore,
        copy_readable: &dyn Fn(&SourceRecord) -> bool,
        original_allowed: &dyn Fn(&SourceRecord) -> bool,
    ) -> bool {
        self.0.iter().all(|input| {
            sources
                .current(&input.reference.source, &input.scope)
                .is_ok_and(|record| {
                    record.revision == input.reference.source_revision
                        && record.content_sha256 == input.sha256
                        && record.kind == input.kind
                        && availability(&record, &input.reference) == &input.availability
                        && if record.kind == SourceKind::AgentArtifact {
                            copy_readable(&record)
                        } else {
                            original_allowed(&record)
                        }
                })
        })
    }
    pub fn has_original(&self) -> bool {
        self.0.iter().any(|i| i.kind != SourceKind::AgentArtifact)
    }
}
