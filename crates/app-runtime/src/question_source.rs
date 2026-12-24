//! Shared native R1 question representation. The supplied admission and live
//! ports still have to prove the actual temporary run; this record is data.
use memoweave_desktop::{UiError, error};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::{Resource, UseScope};
use sha2::{Digest, Sha256};
fn failed() -> UiError {
    error("question_input_unavailable", "本次问题资料已失效。")
}
pub(crate) fn record(
    text: &str,
    device: DeviceId,
    resource: Resource,
    run: RunId,
    epochs: Epochs,
    at: TimeMark,
    label: &str,
) -> SourceRecord {
    let pending = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    SourceRecord {
        schema_version: 1,
        source: SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 1,
        },
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        kind: SourceKind::UserCorrection,
        resource,
        display_name: label.into(),
        mime_type: "text/plain".into(),
        content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
        content_bytes: text.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Known { at: at.clone() },
            captured_at: at.clone(),
            received_at: at.clone(),
            recorded_at: at,
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose: ImportPurpose::ThisRun,
        use_scope: UseScope::RunOnly { run_id: run },
        availability: SourceAvailability {
            raw: pending.clone(),
            transcript: pending.clone(),
            excerpt: pending.clone(),
            image: pending,
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs,
    }
}
pub(crate) fn publish(
    sources: &SourceStore,
    record: SourceRecord,
    text: &str,
    admit: &dyn Fn(&SourceRecord) -> Result<(), UiError>,
    live: &dyn Fn() -> bool,
) -> Result<EvidenceRef, UiError> {
    publish_linked(sources, record, text, vec![], admit, live)
}

pub(crate) fn publish_linked(
    sources: &SourceStore,
    record: SourceRecord,
    text: &str,
    extensions: Vec<RepresentationExtension>,
    admit: &dyn Fn(&SourceRecord) -> Result<(), UiError>,
    live: &dyn Fn() -> bool,
) -> Result<EvidenceRef, UiError> {
    if !live() {
        return Err(failed());
    }
    admit(&record)?;
    let source = sources
        .accept(record, text.as_bytes())
        .map_err(|_| failed())?;
    let source = sources
        .publish_representation_checked(
            &source.source,
            &source.revision,
            RepresentationView {
                source: source.source.clone(),
                revision: source.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: text.into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions,
            },
            false,
            |_| live(),
        )
        .map_err(|_| failed())?;
    if !live() {
        return Err(failed());
    }
    Ok(EvidenceRef {
        source: source.source,
        source_revision: source.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count().try_into().map_err(|_| failed())?,
        },
    })
}
