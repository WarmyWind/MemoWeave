//! Supervised byte-only import. Native parsing never runs inside the Core process.
use crate::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_domain::{Epochs, JobId, RevisionRef, SourceKind, SourceRef, Validate};
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};
#[path = "import_job.rs"]
mod job;
pub use job::*;
#[path = "import_worker_wait.rs"]
mod worker_wait;
use worker_wait::WorkerWait;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportFormat {
    Txt,
    Markdown,
    Docx,
    Pdf,
    Xlsx,
    Pptx,
    Wav,
    Mp3,
    Flac,
    OggOpus,
    Png,
    Jpeg,
}
impl ImportFormat {
    pub fn source_kind(self) -> SourceKind {
        match self {
            Self::Wav | Self::Mp3 | Self::Flac | Self::OggOpus => SourceKind::ImportedAudio,
            Self::Png | Self::Jpeg => SourceKind::ImportedImage,
            _ => SourceKind::ImportedDocument,
        }
    }
    pub fn byte_limit(self) -> usize {
        match self {
            Self::Wav | Self::Mp3 | Self::Flac | Self::OggOpus => 128 << 20,
            Self::Png | Self::Jpeg => 6 << 20,
            _ => 16 << 20,
        }
    }
}
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("import runtime unavailable or changed")]
    NotReady,
    #[error("import input rejected")]
    Invalid,
    #[error("import cancelled or source/job no longer allowed")]
    Revoked,
    #[error("import timed out")]
    Timeout,
    #[error("import parser failed: {0}")]
    ParseFailed(String),
}
pub type ImportCommitGate = Arc<dyn Fn(JobId, &SourceRecord) -> bool + Send + Sync>;
/// Observability only. PIDs are never used as an authorization or kill capability.
#[derive(Debug, Clone, Copy)]
pub enum ImportProgress {
    WorkerReady { broker_pid: u32, worker_pid: u32 },
}
pub struct ImportResult {
    pub source: SourceRef,
    pub input_revision: RevisionRef,
    pub epochs: Epochs,
    pub use_scope: UseScope,
    pub content_sha256: String,
    pub operation_id: JobId,
    pub parser_version: String,
    pub units: Vec<ParsedUnit>,
    pub gaps: Vec<ParseGap>,
    pub gap_reasons: Vec<ImportGapReason>,
    pub audio_layout: Option<AudioLayout>,
    pub image_layout: Option<ImageLayout>,
    pub metadata: Value,
    pub pcm: Zeroizing<Vec<f32>>,
    pub processing_ms: u64,
}
#[derive(Deserialize)]
struct RuntimeFile {
    root: String,
    path: String,
    bytes: u64,
    sha256: String,
}
#[derive(Deserialize)]
struct RuntimeManifest {
    schema_version: u32,
    protocol_version: u32,
    host_control_version: u32,
    trust_domain: String,
    pdfium_v8_enabled: bool,
    pdfium_xfa_enabled: bool,
    files: Vec<RuntimeFile>,
}
pub struct ImportWorkerClient {
    root: PathBuf,
    python: PathBuf,
    identity: String,
    timeout: Duration,
}
impl ImportWorkerClient {
    pub fn open(root: &Path, python: PathBuf) -> Result<Self, ImportError> {
        if !cfg!(windows) {
            return Err(ImportError::NotReady);
        }
        let root = root.canonicalize().map_err(|_| ImportError::NotReady)?;
        let python = python.canonicalize().map_err(|_| ImportError::NotReady)?;
        let bytes = std::fs::read(root.join("specs/ingestion/import-runtime.json"))
            .map_err(|_| ImportError::NotReady)?;
        let manifest: RuntimeManifest =
            serde_json::from_slice(&bytes).map_err(|_| ImportError::NotReady)?;
        if manifest.schema_version != 1
            || manifest.protocol_version != 1
            || manifest.host_control_version != 1
            || manifest.trust_domain != "Imports"
            || manifest.pdfium_v8_enabled
            || manifest.pdfium_xfa_enabled
            || manifest.files.len() > 1000
        {
            return Err(ImportError::NotReady);
        }
        for file in &manifest.files {
            let relative = Path::new(&file.path);
            if relative.is_absolute()
                || relative
                    .components()
                    .any(|p| !matches!(p, std::path::Component::Normal(_)))
            {
                return Err(ImportError::NotReady);
            }
            let base = match file.root.as_str() {
                "workspace" => root.clone(),
                "site_packages" => root.join(".venv/Lib/site-packages"),
                "base_python" => python.parent().ok_or(ImportError::NotReady)?.to_path_buf(),
                _ => return Err(ImportError::NotReady),
            }
            .canonicalize()
            .map_err(|_| ImportError::NotReady)?;
            let path = base
                .join(relative)
                .canonicalize()
                .map_err(|_| ImportError::NotReady)?;
            if !path.starts_with(&base) {
                return Err(ImportError::NotReady);
            }
            let raw = std::fs::read(path).map_err(|_| ImportError::NotReady)?;
            if raw.len() as u64 != file.bytes
                || format!("{:x}", Sha256::digest(&raw)) != file.sha256
            {
                return Err(ImportError::NotReady);
            }
        }
        for required in [
            "workers/import/worker.py",
            "workers/import/broker.py",
            "workers/inference/host/winbox.py",
            "specs/ingestion/format-limits.json",
        ] {
            if !manifest
                .files
                .iter()
                .any(|f| f.root == "workspace" && f.path == required)
            {
                return Err(ImportError::NotReady);
            }
        }
        Ok(Self {
            root,
            python,
            identity: format!("ING.import.v1:{:x}", Sha256::digest(bytes)),
            timeout: Duration::from_secs(180),
        })
    }
    pub fn identity(&self) -> &str {
        &self.identity
    }
    pub fn parse(
        &self,
        source: &SourceRecord,
        raw: &[u8],
        format: ImportFormat,
        job: JobId,
        cancel: &AtomicBool,
        gate: &ImportCommitGate,
    ) -> Result<ImportResult, ImportError> {
        self.parse_monitored(source, raw, format, job, cancel, gate, &|_| {})
    }
    #[allow(clippy::too_many_arguments)]
    pub fn parse_monitored(
        &self,
        source: &SourceRecord,
        raw: &[u8],
        format: ImportFormat,
        job: JobId,
        cancel: &AtomicBool,
        gate: &ImportCommitGate,
        progress: &dyn Fn(ImportProgress),
    ) -> Result<ImportResult, ImportError> {
        self.parse_with_epochs(
            source,
            &source.epochs,
            raw,
            format,
            job,
            cancel,
            gate,
            progress,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn parse_with_epochs(
        &self,
        source: &SourceRecord,
        processing_epochs: &Epochs,
        raw: &[u8],
        format: ImportFormat,
        job: JobId,
        cancel: &AtomicBool,
        gate: &ImportCommitGate,
        progress: &dyn Fn(ImportProgress),
    ) -> Result<ImportResult, ImportError> {
        source.validate().map_err(|_| ImportError::Invalid)?;
        processing_epochs
            .validate()
            .map_err(|_| ImportError::Invalid)?;
        let available = |r: &SourceRecord| {
            r.availability.raw == Availability::Available
                || (r.kind == SourceKind::ImportedImage
                    && r.availability.image == Availability::Available)
        };
        let live = || !cancel.load(Ordering::Acquire) && available(source) && gate(job, source);
        let captured_audio = matches!(
            (&source.kind, format, source.mime_type.as_str()),
            (SourceKind::Microphone, ImportFormat::OggOpus, "audio/ogg")
                | (SourceKind::Microphone | SourceKind::SystemAudio, ImportFormat::Wav, "audio/wav")
        );
        if (source.kind != format.source_kind() && !captured_audio)
            || raw.is_empty()
            || raw.len() > format.byte_limit()
            || raw.len() as u64 != source.content_bytes
            || format!("{:x}", Sha256::digest(raw)) != source.content_sha256
        {
            return Err(ImportError::Invalid);
        }
        if !live() {
            return Err(ImportError::Revoked);
        }
        let mut request = json!({"protocol_version":1,"operation_id":job,"source":source.source,"input_revision":source.revision,"epochs":processing_epochs,"use_scope":source.use_scope,"format":format,"bytes_base64":STANDARD.encode(raw)});
        let mut encoded =
            Zeroizing::new(serde_json::to_vec(&request).map_err(|_| ImportError::Invalid)?);
        encoded.push(b'\n');
        if let Some(Value::String(text)) = request.get_mut("bytes_base64") {
            text.zeroize();
        }
        if encoded.len() > 180 << 20 {
            return Err(ImportError::Invalid);
        }
        if !live() {
            return Err(ImportError::Revoked);
        }
        let mut command = Command::new(&self.python);
        command
            .args(["-I", "-B"])
            .arg(self.root.join("workers/import/broker.py"))
            .arg("--site-packages")
            .arg(self.root.join(".venv/Lib/site-packages"))
            .arg("--limits")
            .arg(self.root.join("specs/ingestion/format-limits.json"))
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .current_dir(self.root.join("workers/import"))
            .env_clear()
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for name in ["SystemRoot", "WINDIR", "LOCALAPPDATA"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = KillChild(
            command.spawn().map_err(|_| ImportError::NotReady)?,
            None,
            vec![],
        );
        let mut input = child.0.stdin.take().ok_or(ImportError::NotReady)?;
        child.2.push(std::thread::spawn(move || {
            let _ = input.write_all(&encoded).and_then(|_| input.flush());
        }));
        let output = child.0.stdout.take().ok_or(ImportError::NotReady)?;
        let (send, receive) = mpsc::sync_channel(2);
        child.2.push(std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut bytes = vec![];
                match reader
                    .by_ref()
                    .take((6 << 20) + 1)
                    .read_until(b'\n', &mut bytes)
                {
                    Ok(0) => break,
                    Ok(_) if bytes.len() <= 6 << 20 => {
                        if send
                            .send(serde_json::from_slice::<Value>(&bytes).map_err(|_| ()))
                            .is_err()
                        {
                            break;
                        }
                    }
                    _ => {
                        let _ = send.send(Err(()));
                        break;
                    }
                }
            }
        }));
        let start = Instant::now();
        let mut ready = false;
        let mut host_ready = false;
        let mut trusted_worker_pid = 0;
        let mut count = 0;
        let mut pcm = Zeroizing::new(Vec::<f32>::new());
        let result = (|| {
            loop {
                // Consume the trusted host's FIRST control record even when a
                // cancellation arrives during launch. It transfers a real wait
                // handle before any untrusted parser output is relayed.
                if host_ready && !live() {
                    return Err(ImportError::Revoked);
                }
                if start.elapsed() > self.timeout {
                    return Err(ImportError::Timeout);
                }
                let message = match receive.recv_timeout(Duration::from_millis(20)) {
                    Ok(Ok(v)) => v,
                    Ok(Err(_)) => return Err(ImportError::ParseFailed("invalid_protocol".into())),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => return Err(ImportError::ParseFailed("worker_closed".into())),
                };
                count += 1;
                if !host_ready {
                    if message["type"] != "import_host_ready"
                        || message["control_version"] != 1
                        || message["broker_pid"] != child.0.id()
                    {
                        return Err(ImportError::NotReady);
                    }
                    child.1 = Some(WorkerWait::from_trusted_host(&message)?);
                    trusted_worker_pid = message["worker_pid"]
                        .as_u64()
                        .and_then(|p| u32::try_from(p).ok())
                        .filter(|p| *p > 0)
                        .ok_or(ImportError::NotReady)?;
                    host_ready = true;
                    continue;
                }
                if count > 245 {
                    return Err(ImportError::Invalid);
                }
                if message["type"] == "ready" {
                    if ready
                        || message["protocol_version"] != 1
                        || message["isolation"] != "windows_appcontainer_imports"
                    {
                        return Err(ImportError::NotReady);
                    }
                    let pdf_available = message["pdf_available"].as_bool().unwrap_or(true);
                    if format == ImportFormat::Pdf && !pdf_available {
                        return Err(ImportError::ParseFailed("pdf_parser_unavailable".into()));
                    }
                    let pdf_ready = message["pdfium_disabled_features"] == json!(["V8", "XFA"]);
                    let non_pdf_lazy_ok = format != ImportFormat::Pdf
                        && !pdf_available
                        && message["pdfium_disabled_features"] == json!([]);
                    if !pdf_ready && !non_pdf_lazy_ok {
                        return Err(ImportError::NotReady);
                    }
                    ready = true;
                    let worker_pid = message["process_id"]
                        .as_u64()
                        .and_then(|p| u32::try_from(p).ok())
                        .filter(|p| *p > 0)
                        .ok_or(ImportError::Invalid)?;
                    if worker_pid != trusted_worker_pid {
                        return Err(ImportError::Invalid);
                    }
                    progress(ImportProgress::WorkerReady {
                        broker_pid: child.0.id(),
                        worker_pid,
                    });
                    continue;
                }
                if !ready {
                    return Err(ImportError::ParseFailed("not_ready".into()));
                }
                for (name, expected) in [
                    ("operation_id", json!(job)),
                    ("source", json!(source.source)),
                    ("input_revision", json!(source.revision)),
                    ("epochs", json!(processing_epochs)),
                    ("use_scope", json!(source.use_scope)),
                ] {
                    if message[name] != expected {
                        return Err(ImportError::Revoked);
                    }
                }
                match message["type"].as_str() {
                    Some("audio_part") => {
                        if format.source_kind() != SourceKind::ImportedAudio {
                            return Err(ImportError::Invalid);
                        }
                        let from = message["start_sample"]
                            .as_u64()
                            .ok_or(ImportError::Invalid)?;
                        let to = message["end_sample"].as_u64().ok_or(ImportError::Invalid)?;
                        if from != pcm.len() as u64
                            || to <= from
                            || to - from > 480000
                            || to > 115200000
                        {
                            return Err(ImportError::Invalid);
                        }
                        let bytes = Zeroizing::new(
                            STANDARD
                                .decode(
                                    message["pcm_f32_base64"]
                                        .as_str()
                                        .ok_or(ImportError::Invalid)?,
                                )
                                .map_err(|_| ImportError::Invalid)?,
                        );
                        if bytes.len() as u64 != (to - from) * 4 {
                            return Err(ImportError::Invalid);
                        }
                        for bytes in bytes.as_chunks::<4>().0 {
                            let value = f32::from_le_bytes(*bytes);
                            if !value.is_finite() || value.abs() > 2.0 {
                                return Err(ImportError::Invalid);
                            }
                            pcm.push(value);
                        }
                    }
                    Some("error") => {
                        let code = message["code"]
                            .as_str()
                            .filter(|s| {
                                s.len() <= 64
                                    && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                            })
                            .unwrap_or("parse_failed");
                        return Err(ImportError::ParseFailed(code.into()));
                    }
                    Some("result") => {
                        if message["semantic_adoption"] != "unreviewed" {
                            return Err(ImportError::Invalid);
                        }
                        let raw_gaps = message["gaps"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        let parsed_gaps: Vec<ParseGap> =
                            serde_json::from_value(message["gaps"].clone())
                                .map_err(|_| ImportError::Invalid)?;
                        let audio_layout: Option<AudioLayout> =
                            serde_json::from_value(message["audio_layout"].clone())
                                .map_err(|_| ImportError::Invalid)?;
                        let image_layout: Option<ImageLayout> =
                            serde_json::from_value(message["image_layout"].clone())
                                .map_err(|_| ImportError::Invalid)?;
                        let gap_reasons = crate::gap_reasons::summarize_raw_gap_values(
                            &raw_gaps,
                            &parsed_gaps,
                            image_layout.is_some(),
                            audio_layout.is_some(),
                        );
                        let mut metadata = message["metadata"].clone();
                        if !gap_reasons.is_empty() {
                            if !metadata.is_object() {
                                metadata = json!({});
                            }
                            if let Some(obj) = metadata.as_object_mut() {
                                obj.insert(
                                    "gap_reasons".into(),
                                    serde_json::to_value(&gap_reasons)
                                        .map_err(|_| ImportError::Invalid)?,
                                );
                            }
                        }
                        let result = ImportResult {
                            source: source.source.clone(),
                            input_revision: source.revision.clone(),
                            epochs: processing_epochs.clone(),
                            use_scope: source.use_scope.clone(),
                            content_sha256: source.content_sha256.clone(),
                            operation_id: job,
                            parser_version: self.identity.clone(),
                            units: serde_json::from_value(message["units"].clone())
                                .map_err(|_| ImportError::Invalid)?,
                            gaps: parsed_gaps,
                            gap_reasons,
                            audio_layout,
                            image_layout,
                            metadata,
                            pcm,
                            processing_ms: message["processing_ms"]
                                .as_u64()
                                .ok_or(ImportError::Invalid)?,
                        };
                        if result.units.len() > 20000
                            || result.units.iter().map(|u| u.text.len()).sum::<usize>() > 4 << 20
                            || result.gaps.len() > 20000
                        {
                            return Err(ImportError::Invalid);
                        }
                        if let Some(audio) = &result.audio_layout {
                            if format.source_kind() != SourceKind::ImportedAudio
                                || audio.channels != 1
                                || audio.sample_rate != 16000
                                || audio.samples_per_channel != result.pcm.len() as u64
                            {
                                return Err(ImportError::Invalid);
                            }
                        } else if !result.pcm.is_empty() {
                            return Err(ImportError::Invalid);
                        }
                        if let Some(image) = &result.image_layout
                            && (format.source_kind() != SourceKind::ImportedImage
                                || image.width == 0
                                || image.height == 0
                                || u64::from(image.width) * u64::from(image.height) > 16000000)
                        {
                            return Err(ImportError::Invalid);
                        }
                        if (format.source_kind() == SourceKind::ImportedAudio)
                            != result.audio_layout.is_some()
                            || (format.source_kind() == SourceKind::ImportedImage)
                                != result.image_layout.is_some()
                            || result.units.iter().any(|u| {
                                u.audio_range.is_some()
                                    || !match (&format, &u.unit) {
                                        (
                                            ImportFormat::Txt
                                                | ImportFormat::Markdown
                                                | ImportFormat::Xlsx
                                                | ImportFormat::Pptx,
                                            DocumentUnit::Text,
                                        ) => true,
                                        (
                                            ImportFormat::Docx,
                                            DocumentUnit::DocxParagraph {
                                                paragraph_zero_based: n,
                                            },
                                        ) => *n < 20000,
                                        (
                                            ImportFormat::Docx,
                                            DocumentUnit::DocxCell {
                                                table_zero_based: t,
                                                row_zero_based: r,
                                                column_zero_based: c,
                                            },
                                        ) => *t < 20000 && *r < 20000 && *c < 20000,
                                        (
                                            ImportFormat::Pdf,
                                            DocumentUnit::PdfPage { page_one_based: n },
                                        ) => (1..=500).contains(n),
                                        _ => false,
                                    }
                            })
                        {
                            return Err(ImportError::Invalid);
                        }
                        if !live() {
                            return Err(ImportError::Revoked);
                        }
                        return Ok(result);
                    }
                    _ => return Err(ImportError::Invalid),
                }
            }
        })();
        // Release bounded output sends before joining their owning reader.
        drop(receive);
        child.join()?;
        result
    }
}
struct KillChild(Child, Option<WorkerWait>, Vec<std::thread::JoinHandle<()>>);
impl KillChild {
    fn join(&mut self) -> Result<(), ImportError> {
        let _ = self.0.kill();
        self.0.wait().map_err(|_| ImportError::NotReady)?;
        if let Some(worker) = self.1.take() {
            worker.join()?;
        }
        for thread in self.2.drain(..) {
            thread.join().map_err(|_| ImportError::NotReady)?;
        }
        Ok(())
    }
}
impl Drop for KillChild {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

pub fn publish_import(
    sources: &SourceStore,
    source: &SourceRecord,
    parsed: &ImportResult,
    gate: &ImportCommitGate,
) -> Result<SourceRecord, ImportError> {
    if parsed.source != source.source
        || parsed.input_revision != source.revision
        || parsed.content_sha256 != source.content_sha256
        || parsed.epochs != source.epochs
        || parsed.use_scope != source.use_scope
        || !gate(parsed.operation_id, source)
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
        .publish_representation_checked(
            &source.source,
            &source.revision,
            view,
            !parsed.gaps.is_empty(),
            |r| {
                gate(parsed.operation_id, r)
                    && r.use_scope == parsed.use_scope
                    && r.availability.raw == Availability::Available
            },
        )
        .map_err(|_| ImportError::Revoked)
}
