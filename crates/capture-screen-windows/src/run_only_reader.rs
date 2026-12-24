//! One selected foreground window -> local OCR -> ephemeral, scoped observation.
//! No SourceStore, database, RET indexing or long-term publication is involved.
use crate::{
    native::NativeWindowSession,
    text_diff::ScreenTextDocument,
    text_parser::{ParseFrame, ScreenCommitGate, VisibleTextParser},
    worker_client::CaptureWorkerClient,
    *,
};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_model_gateway::*;
use memoweave_policy::{Channel, Resource, UseScope};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use zeroize::Zeroizing;

/// Native caller supplies its current run, epochs and observation clock anchor.
/// This is not deserialized from a tool's model-generated arguments.
pub struct RunOnlyReadContext {
    pub run: RunId,
    pub device: DeviceId,
    pub epochs: Epochs,
    pub time: TemporalContext,
}

pub struct RunOnlyWindowText {
    pub source: SourceRecord,
    pub document: ScreenTextDocument,
    /// Retained only by the current run owner; dropping releases the pixels.
    pub png: Zeroizing<Vec<u8>>,
    pub frame_time_100ns: i64,
    pub capture_ms: f64,
    pub parse_ms: f64,
}

pub struct RunOnlyWindowReader {
    capture: CaptureWorkerClient,
    ocr: Arc<LocalProvider>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WindowReadPhase {
    Capturing,
    Recognizing,
    /// PNG decoding and request construction have finished. The fixed local
    /// provider is now called; this does not claim GPU execution has begun.
    InferenceRequested,
    Complete,
}
pub type WindowReadProgress = Arc<dyn Fn(WindowReadPhase) + Send + Sync>;
struct ObservedProvider {
    inner: JobBoundLocalProvider,
    progress: WindowReadProgress,
}
impl ModelProvider for ObservedProvider {
    fn capability(&self) -> Capability {
        self.inner.capability()
    }
    fn model_identity(&self) -> &str {
        self.inner.model_identity()
    }
    fn request_epochs(&self, job: JobId, epochs: &Epochs) -> Epochs {
        self.inner.request_epochs(job, epochs)
    }
    fn infer(&self, request: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        (self.progress)(WindowReadPhase::InferenceRequested);
        self.inner.infer(request)
    }
}
impl RunOnlyWindowReader {
    pub fn new(capture: CaptureWorkerClient, ocr: Arc<LocalProvider>) -> Result<Self, ScreenError> {
        if ocr.capability() != Capability::Ocr {
            return Err(ScreenError::Invalid);
        }
        Ok(Self { capture, ocr })
    }

    pub fn read(
        &self,
        lease: &NativeWindowSession,
        context: RunOnlyReadContext,
        gate: ScreenGate,
        cancel: Arc<AtomicBool>,
    ) -> Result<RunOnlyWindowText, ScreenError> {
        self.read_with_progress(lease, context, gate, cancel, Arc::new(|_| {}))
    }
    /// Local progress only; it cannot replace or extend the supplied authority.
    pub fn read_with_progress(
        &self,
        lease: &NativeWindowSession,
        context: RunOnlyReadContext,
        gate: ScreenGate,
        cancel: Arc<AtomicBool>,
        progress: WindowReadProgress,
    ) -> Result<RunOnlyWindowText, ScreenError> {
        context
            .epochs
            .validate()
            .map_err(|_| ScreenError::Invalid)?;
        context.time.validate().map_err(|_| ScreenError::Invalid)?;
        let window = lease.identity().clone();
        let epochs = context.epochs;
        let started = Instant::now();
        progress(WindowReadPhase::Capturing);
        let image = self
            .capture
            .capture(&window, &epochs, gate.clone(), &cancel)?;
        let capture_ms = started.elapsed().as_secs_f64() * 1000.0;
        let exact_window = window.clone();
        let exact_epochs = epochs.clone();
        let viewport = image.viewport;
        let cancelled = cancel.clone();
        let live: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            !cancelled.load(Ordering::Acquire)
                && gate(&exact_window, &exact_epochs)
                && crate::native::visibility(&exact_window)
                    .is_ok_and(|v| v == (Visibility::Foreground, Some(viewport)))
        });
        if !live() {
            return Err(ScreenError::Revoked);
        }
        let pending = Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        };
        let source = SourceRecord {
            schema_version: 1,
            source: SourceRef {
                device_id: context.device,
                stream_id: StreamId::new(),
                sequence: 1,
            },
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: SourceKind::Screen,
            resource: Resource {
                channel: Channel::Window,
                id: format!("agent-window-{}", window.session_id),
            },
            display_name: "本次会话可见窗口".into(),
            mime_type: "image/png".into(),
            content_sha256: format!("{:x}", Sha256::digest(&*image.png)),
            content_bytes: image.png.len() as u64,
            time: context.time,
            provenance: None,
            purpose: ImportPurpose::ThisRun,
            use_scope: UseScope::RunOnly {
                run_id: context.run,
            },
            availability: SourceAvailability {
                raw: Availability::Available,
                image: Availability::Available,
                transcript: pending.clone(),
                excerpt: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs.clone(),
        };
        let job = JobId::new();
        let permit = ModelJobPermit {
            job,
            epochs,
            use_scope: source.use_scope.clone(),
            inputs: vec![BoundModelInput {
                source: source.source.clone(),
                revision: source.revision.clone(),
            }],
        };
        let exact = serde_json::to_vec(&permit).map_err(|_| ScreenError::Invalid)?;
        let eligible = live.clone();
        let bound = JobBoundLocalProvider::new(
            self.ocr.clone(),
            permit,
            cancel,
            Arc::new(move |p| eligible() && serde_json::to_vec(p).is_ok_and(|v| v == exact)),
        )
        .map_err(|_| ScreenError::Revoked)?;
        let record = source.clone();
        let current_window = window.clone();
        let commit: ScreenCommitGate = Arc::new(move |operation, input, candidate| {
            operation == job
                && *candidate == current_window
                && input.source == record.source
                && input.revision == record.revision
                && input.content_sha256 == record.content_sha256
                && input.content_bytes == record.content_bytes
                && input.use_scope == record.use_scope
                && input.epochs == record.epochs
                && live()
        });
        let started = Instant::now();
        progress(WindowReadPhase::Recognizing);
        // UIA has no verified positive capability on the installed baseline.
        // This path therefore uses the existing fixed local OCR provider.
        let document = VisibleTextParser::new(Arc::new(ObservedProvider {
            inner: bound,
            progress: progress.clone(),
        }))?
        .parse(
            &source,
            &image.png,
            ParseFrame {
                operation_id: job,
                window,
                viewport,
                region: None,
                regions: vec![],
                display_scale: None,
                document_zoom: None,
            },
            vec![],
            &commit,
        )?;
        progress(WindowReadPhase::Complete);
        if !commit(job, &source, &document.window) {
            return Err(ScreenError::Revoked);
        }
        Ok(RunOnlyWindowText {
            source,
            document,
            png: image.png,
            frame_time_100ns: image.frame_time_100ns,
            capture_ms,
            parse_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }
}
