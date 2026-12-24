//! Root-bound current job authority is separate from immutable capture epochs.
use super::*;
#[derive(Debug, Clone)]
pub struct ImportJobInput {
    pub job: JobId,
    pub source: SourceRecord,
    pub processing_epochs: Epochs,
    pub parser_identity: String,
}
pub type ImportJobGate = Arc<dyn Fn(&ImportJobInput) -> bool + Send + Sync>;
/// No Deserialize. Root must bind the actual live lease, POL and source state;
/// a serialized job ID or source capture epoch cannot create this authority.
pub struct BoundImportJob {
    input: ImportJobInput,
    gate: ImportJobGate,
}
impl BoundImportJob {
    pub fn new(input: ImportJobInput, gate: ImportJobGate) -> Result<Self, ImportError> {
        input.source.validate().map_err(|_| ImportError::Invalid)?;
        input
            .processing_epochs
            .validate()
            .map_err(|_| ImportError::Invalid)?;
        if input.parser_identity.is_empty() || input.parser_identity.len() > 256 {
            return Err(ImportError::Invalid);
        }
        if !gate(&input) {
            return Err(ImportError::Revoked);
        }
        Ok(Self { input, gate })
    }
    pub fn input(&self) -> &ImportJobInput {
        &self.input
    }
    pub fn is_live(&self) -> bool {
        (self.gate)(&self.input)
    }
    pub(crate) fn adapter(&self) -> ImportCommitGate {
        let input = self.input.clone();
        let gate = self.gate.clone();
        Arc::new(move |job, source| {
            job == input.job
                && source.source == input.source.source
                && source.revision == input.source.revision
                && source.use_scope == input.source.use_scope
                && source.content_sha256 == input.source.content_sha256
                && source.epochs == input.source.epochs
                && gate(&input)
        })
    }
    pub fn parse(
        &self,
        client: &ImportWorkerClient,
        raw: &[u8],
        format: ImportFormat,
        cancel: &AtomicBool,
    ) -> Result<ImportResult, ImportError> {
        self.parse_monitored(client, raw, format, cancel, &|_| {})
    }
    pub fn parse_monitored(
        &self,
        client: &ImportWorkerClient,
        raw: &[u8],
        format: ImportFormat,
        cancel: &AtomicBool,
        progress: &dyn Fn(ImportProgress),
    ) -> Result<ImportResult, ImportError> {
        if client.identity() != self.input.parser_identity {
            return Err(ImportError::NotReady);
        }
        if !self.is_live() {
            return Err(ImportError::Revoked);
        }
        client.parse_with_epochs(
            &self.input.source,
            &self.input.processing_epochs,
            raw,
            format,
            self.input.job,
            cancel,
            &self.adapter(),
            progress,
        )
    }
    pub fn publish(
        &self,
        sources: &SourceStore,
        parsed: &ImportResult,
    ) -> Result<SourceRecord, ImportError> {
        let source = &self.input.source;
        if !self.is_live()
            || parsed.source != source.source
            || parsed.input_revision != source.revision
            || parsed.content_sha256 != source.content_sha256
            || parsed.epochs != self.input.processing_epochs
            || parsed.use_scope != source.use_scope
            || parsed.operation_id != self.input.job
            || parsed.parser_version != self.input.parser_identity
        {
            return Err(ImportError::Revoked);
        }
        let view = RepresentationView {
            source: source.source.clone(),
            revision: source.revision.clone(),
            units: parsed.units.clone(),
            gaps: parsed.gaps.clone(),
            audio_layout: parsed.audio_layout.clone(),
            image_layout: parsed.image_layout.clone(),
            extensions: vec![RepresentationExtension {
                namespace: "ING.import".into(),
                schema_version: 1,
                artifact: TextArtifact::Excerpt,
                payload: json!({"parser_version":parsed.parser_version,"metadata":parsed.metadata}),
                dependencies: vec![],
            }],
        };
        sources
            .publish_representation_for_job(
                &source.source,
                &source.revision,
                view,
                !parsed.gaps.is_empty(),
                &self.input.processing_epochs,
                |r| {
                    self.is_live()
                        && r.source == source.source
                        && r.use_scope == source.use_scope
                        && r.epochs == source.epochs
                        && r.content_sha256 == source.content_sha256
                        && r.availability.raw == Availability::Available
                },
            )
            .map_err(|_| ImportError::Revoked)
    }
    pub fn enrich_image(
        &self,
        provider: &memoweave_model_gateway::LocalProvider,
        raw: &[u8],
        parsed: &mut ImportResult,
        cancel: &AtomicBool,
    ) -> Result<(), ImportError> {
        if !self.is_live() || parsed.operation_id != self.input.job {
            return Err(ImportError::Revoked);
        }
        crate::import_media::enrich_import_image_with_epochs(
            provider,
            &self.input.source,
            &self.input.processing_epochs,
            raw,
            parsed,
            cancel,
            &self.adapter(),
        )
    }
}
