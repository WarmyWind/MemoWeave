use memoweave_domain::*;
use memoweave_policy::{Channel, Resource, UseScope};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportPurpose {
    Background,
    Template,
    ThisRun,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    NotCollected,
    Pending,
    ParseFailed,
    Expired,
    Excluded,
    Deleted,
    FileMissing,
    Corrupt,
    PermissionDenied,
    Occluded,
    Paused,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Availability {
    Available,
    Unavailable { reason: UnavailableReason },
    Partial { reason: UnavailableReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SourceAvailability {
    pub raw: Availability,
    pub transcript: Availability,
    pub excerpt: Availability,
    pub image: Availability,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingState {
    Received,
    Parsing,
    PartiallyParsed,
    Parsed,
    MemoryPending,
    Understood,
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceLifecycle {
    #[default]
    Active,
    Excluded,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceRecord {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub source: SourceRef,
    /// Every representation change creates an immutable revision. A raw import
    /// receipt alone does not assert that text/OCR/meaning has been extracted.
    pub revision: RevisionRef,
    pub kind: SourceKind,
    pub resource: Resource,
    pub display_name: String,
    pub mime_type: String,
    pub content_sha256: String,
    pub content_bytes: u64,
    pub time: TemporalContext,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<SourceProvenance>,
    pub purpose: ImportPurpose,
    pub use_scope: UseScope,
    pub availability: SourceAvailability,
    pub processing: ProcessingState,
    #[serde(default)]
    pub lifecycle: SourceLifecycle,
    pub epochs: Epochs,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceProvenance {
    pub public_source_url: Option<String>,
    pub license: Option<String>,
    pub original_time: OccurrenceTime,
    /// Explicitly synthetic scheduling never replaces the original provenance.
    pub simulation_override: Option<OccurrenceTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DocumentUnit {
    Text,
    PdfPage {
        page_one_based: u32,
    },
    DocxParagraph {
        paragraph_zero_based: u32,
    },
    DocxCell {
        table_zero_based: u32,
        row_zero_based: u32,
        column_zero_based: u32,
    },
    TranscriptSegment {
        segment_zero_based: u32,
    },
    UserStatement,
    OcrLine {
        line_zero_based: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EvidenceLocator {
    Audio {
        start_sample: u64,
        end_sample: u64,
        sample_rate: u32,
        channel: u16,
    },
    /// Offsets are Unicode scalar indices into this exact parsed unit, not UTF-8 bytes.
    Text {
        unit: DocumentUnit,
        start_char: u32,
        end_char: u32,
    },
    Screen {
        left: u32,
        top: u32,
        width: u32,
        height: u32,
        image_width: u32,
        image_height: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct EvidenceRef {
    pub source: SourceRef,
    pub source_revision: RevisionRef,
    pub locator: EvidenceLocator,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EvidenceContract {
    pub reference: EvidenceRef,
    pub availability: SourceAvailability,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ParsedUnit {
    pub unit: DocumentUnit,
    pub text: String,
    pub audio_range: Option<EvidenceLocator>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepresentationView {
    pub source: SourceRef,
    pub revision: RevisionRef,
    pub units: Vec<ParsedUnit>,
    #[serde(default)]
    pub gaps: Vec<ParseGap>,
    pub audio_layout: Option<AudioLayout>,
    pub image_layout: Option<ImageLayout>,
    /// Producer-owned metadata, encrypted and versioned with this view.
    /// Consumers validate their schema; metadata grants no authority.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<RepresentationExtension>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepresentationExtension {
    pub namespace: String,
    pub schema_version: u32,
    pub artifact: TextArtifact,
    pub payload: serde_json::Value,
    /// Every text copied from an explicit correction keeps its source witness.
    #[serde(default)]
    pub dependencies: Vec<EvidenceRef>,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextArtifact {
    Transcript,
    Excerpt,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ParseGap {
    pub unit: Option<DocumentUnit>,
    pub audio_range: Option<EvidenceLocator>,
    pub reason: UnavailableReason,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AudioLayout {
    pub samples_per_channel: u64,
    pub sample_rate: u32,
    pub channels: u16,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ImageLayout {
    pub width: u32,
    pub height: u32,
}

/// Pure position resolution. Policy and current availability must be applied by
/// EvidenceResolver before invoking this function; it grants no access itself.
pub fn resolve_position(
    reference: &EvidenceRef,
    view: &RepresentationView,
) -> Result<Option<String>, IngestionError> {
    reference.validate()?;
    if reference.source != view.source || reference.source_revision != view.revision {
        return Err(IngestionError::Conflict);
    }
    match &reference.locator {
        EvidenceLocator::Text {
            unit,
            start_char,
            end_char,
        } => {
            let text = &view
                .units
                .iter()
                .find(|x| x.unit == *unit)
                .ok_or_else(|| {
                    IngestionError::Unavailable(
                        view.gaps
                            .iter()
                            .find(|gap| gap.unit.is_none() || gap.unit.as_ref() == Some(unit))
                            .map(|gap| gap.reason.clone())
                            .unwrap_or(UnavailableReason::NotCollected),
                    )
                })?
                .text;
            if *end_char as usize > text.chars().count() {
                return Err(IngestionError::Invalid);
            }
            Ok(Some(
                text.chars()
                    .skip(*start_char as usize)
                    .take((end_char - start_char) as usize)
                    .collect(),
            ))
        }
        EvidenceLocator::Audio {
            end_sample,
            sample_rate,
            channel,
            ..
        } => {
            let audio = view
                .audio_layout
                .as_ref()
                .ok_or(IngestionError::Unavailable(UnavailableReason::NotCollected))?;
            if *end_sample > audio.samples_per_channel
                || *sample_rate != audio.sample_rate
                || *channel >= audio.channels
            {
                return Err(IngestionError::Invalid);
            }
            Ok(None)
        }
        EvidenceLocator::Screen {
            image_width,
            image_height,
            ..
        } => {
            let image = view
                .image_layout
                .as_ref()
                .ok_or(IngestionError::Unavailable(UnavailableReason::NotCollected))?;
            if *image_width != image.width || *image_height != image.height {
                return Err(IngestionError::Invalid);
            }
            Ok(None)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ResolvedEvidence {
    pub reference: EvidenceRef,
    pub current_revision: RevisionRef,
    pub availability: SourceAvailability,
    /// Only resolved text is returned. Workers never receive an app-private path.
    pub exact_text: Option<String>,
    pub use_scope: UseScope,
    pub canonical_group: String,
    pub time: TemporalContext,
    pub source_kind: SourceKind,
}
pub trait EvidenceResolver: Send + Sync {
    /// Native, synchronous read optimization only. The opaque guard grants no
    /// access and is deliberately not Send; every resolve still rechecks access.
    fn read_snapshot(
        &self,
        _source: &SourceRef,
        _revision: &RevisionRef,
        _scope: &UseScope,
    ) -> Result<Box<dyn EvidenceReadSnapshot + '_>, IngestionError> {
        Ok(Box::new(()))
    }
    /// Implementations recheck TODAY's policy/deletion state even for old revisions.
    fn resolve(
        &self,
        reference: &EvidenceRef,
        scope: &UseScope,
    ) -> Result<ResolvedEvidence, IngestionError>;
    /// Metadata-only lifecycle port. Content access still requires resolve.
    fn lifecycle_affected(
        &self,
        _targets: &[SourceRef],
    ) -> Result<AffectedEvidence, IngestionError> {
        Err(IngestionError::Unavailable(UnavailableReason::Unsupported))
    }
}
pub trait EvidenceReadSnapshot {}
impl EvidenceReadSnapshot for () {}

#[derive(Debug, Clone)]
pub struct AffectedEvidence {
    pub(crate) source_keys: std::collections::BTreeSet<String>,
    pub(crate) revisions: std::collections::BTreeSet<RevisionId>,
}
impl AffectedEvidence {
    pub fn includes(&self, reference: &EvidenceRef) -> bool {
        self.source_keys
            .contains(&reference.source.idempotency_key())
            || self
                .revisions
                .contains(&reference.source_revision.revision_id)
    }
    pub fn revision_ids(&self) -> impl Iterator<Item = &RevisionId> {
        self.revisions.iter()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IngestionError {
    #[error("source or evidence contract rejected")]
    Invalid,
    #[error("source unavailable: {0:?}")]
    Unavailable(UnavailableReason),
    #[error("source revision conflict")]
    Conflict,
    #[error("source persistence failed: {0}")]
    Persistence(String),
}
impl EvidenceRef {
    pub fn validate(&self) -> Result<(), IngestionError> {
        self.source
            .validate()
            .map_err(|_| IngestionError::Invalid)?;
        if self.source_revision.number == 0 || self.source_revision.number > MAX_WIRE_INTEGER {
            return Err(IngestionError::Invalid);
        }
        let valid = match &self.locator {
            EvidenceLocator::Audio {
                start_sample,
                end_sample,
                sample_rate,
                channel,
            } => {
                start_sample < end_sample
                    && *end_sample <= MAX_WIRE_INTEGER
                    && *sample_rate >= 8000
                    && *sample_rate <= 192000
                    && *channel < 32
            }
            EvidenceLocator::Text {
                unit,
                start_char,
                end_char,
            } => {
                start_char < end_char
                    && !matches!(unit, DocumentUnit::PdfPage { page_one_based: 0 })
            }
            EvidenceLocator::Screen {
                left,
                top,
                width,
                height,
                image_width,
                image_height,
            } => {
                *width > 0
                    && *height > 0
                    && left.checked_add(*width).is_some_and(|x| x <= *image_width)
                    && top.checked_add(*height).is_some_and(|y| y <= *image_height)
            }
        };
        if !valid {
            return Err(IngestionError::Invalid);
        }
        Ok(())
    }
}
impl SourceRecord {
    pub fn validate(&self) -> Result<(), IngestionError> {
        self.source
            .validate()
            .map_err(|_| IngestionError::Invalid)?;
        self.epochs
            .validate()
            .map_err(|_| IngestionError::Invalid)?;
        self.time.validate().map_err(|_| IngestionError::Invalid)?;
        if self.schema_version != 1
            || self.revision.number == 0
            || self.revision.number > MAX_WIRE_INTEGER
            || self.resource.id.is_empty()
            || self.mime_type.is_empty()
            || self.content_bytes > 128 << 20
            || self.content_sha256.len() != 64
            || !self.content_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(IngestionError::Invalid);
        }
        if (self.purpose == ImportPurpose::ThisRun)
            != matches!(self.use_scope, UseScope::RunOnly { .. })
        {
            return Err(IngestionError::Invalid);
        }
        let channel = match self.kind {
            SourceKind::Microphone => Channel::Microphone,
            SourceKind::SystemAudio => Channel::SystemAudio,
            SourceKind::Screen => Channel::Window,
            SourceKind::ImportedDocument | SourceKind::AgentArtifact => Channel::File,
            SourceKind::ImportedAudio => Channel::ImportedAudio,
            SourceKind::ImportedImage => Channel::ImportedImage,
            SourceKind::UserCorrection => Channel::TextInput,
        };
        if self.resource.channel != channel {
            return Err(IngestionError::Invalid);
        }
        if let Some(provenance) = &self.provenance {
            provenance
                .original_time
                .validate()
                .map_err(|_| IngestionError::Invalid)?;
            if let Some(simulation) = &provenance.simulation_override {
                simulation.validate().map_err(|_| IngestionError::Invalid)?;
                if *simulation != self.time.occurred {
                    return Err(IngestionError::Invalid);
                }
            }
        }
        Ok(())
    }
}
