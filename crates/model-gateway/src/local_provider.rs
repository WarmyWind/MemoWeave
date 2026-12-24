//! Fixed local model adapter. Requests contain bytes/text, never file or network commands.
use crate::*;
use memoweave_domain::{MAX_WIRE_INTEGER, Validate};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

const INPUT_LIMIT: usize = 8 << 20;
const OUTPUT_LIMIT: u64 = 2 << 20;

#[derive(Clone)]
pub struct LocalProviderConfig {
    /// The base interpreter, not the venv redirector (which creates a child process).
    pub python: PathBuf,
    pub broker: PathBuf,
    pub site_packages: PathBuf,
    pub schema: PathBuf,
    pub model_root: PathBuf,
    pub memory_mb: u32,
    pub timeout: Duration,
}

struct Host {
    child: Child,
    input: Option<mpsc::SyncSender<Vec<u8>>>,
    output: mpsc::Receiver<Result<Value, String>>,
    ready: bool,
}
impl Host {
    fn start(
        config: &LocalProviderConfig,
        manifest: &ModelManifest,
        identity: &str,
        cpu_only: bool,
    ) -> Result<Self, InferenceError> {
        if !cfg!(windows) {
            return Err(InferenceError::NotReady(
                "Windows AppContainer required".into(),
            ));
        }
        let mut cmd = Command::new(&config.python);
        if cpu_only {
            cmd.arg("-I")
                .arg("-B")
                .arg(&config.broker)
                .arg("--native-device")
                .arg("cpu");
        } else {
            cmd.args(["-I", "-B"]).arg(&config.broker);
        }
        cmd.arg("--site-packages")
            .arg(&config.site_packages)
            .arg("--schema")
            .arg(&config.schema)
            .arg("--capability")
            .arg(
                serde_json::to_value(manifest.capability)
                    .unwrap()
                    .as_str()
                    .unwrap(),
            )
            .arg("--model-root")
            .arg(&config.model_root)
            .arg("--model-identity")
            .arg(identity)
            .arg("--memory-mb")
            .arg(config.memory_mb.to_string())
            .current_dir(
                config
                    .broker
                    .parent()
                    .ok_or_else(|| InferenceError::NotReady("broker directory".into()))?,
            )
            .env_clear()
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Paths only. Never inherit API credentials, proxy settings or arbitrary model flags.
        for name in ["SystemRoot", "WINDIR", "LOCALAPPDATA", "PATH"] {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|_| InferenceError::NotReady("broker executable".into()))?;
        let mut input = child.stdin.take().expect("piped input");
        let (send, receive) = mpsc::sync_channel::<Vec<u8>>(1);
        std::thread::spawn(move || {
            for bytes in receive {
                if input.write_all(&bytes).and_then(|_| input.flush()).is_err() {
                    break;
                }
            }
        });
        let output = child.stdout.take().expect("piped output");
        let (send_out, receive_out) = mpsc::sync_channel(16);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut line = vec![];
                match reader
                    .by_ref()
                    .take(OUTPUT_LIMIT + 1)
                    .read_until(b'\n', &mut line)
                {
                    Ok(0) => break,
                    Ok(_) if line.len() as u64 <= OUTPUT_LIMIT => {
                        let value = serde_json::from_slice(&line)
                            .map_err(|_| "invalid_worker_json".to_owned());
                        if send_out.send(value).is_err() {
                            break;
                        }
                    }
                    _ => {
                        let _ = send_out.send(Err("worker_output_limit".into()));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            input: Some(send),
            output: receive_out,
            ready: false,
        })
    }
    fn stop(&mut self) {
        self.input.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct LocalProvider {
    config: LocalProviderConfig,
    manifest: ModelManifest,
    identity: String,
    host: Mutex<Option<Host>>,
    cpu_only: bool,
}
impl LocalProvider {
    pub fn open(mut config: LocalProviderConfig) -> Result<Self, InferenceError> {
        if !(64..=8192).contains(&config.memory_mb)
            || config.timeout.is_zero()
            || config.timeout > Duration::from_secs(600)
        {
            return Err(InferenceError::Rejected("runtime limits".into()));
        }
        if !config.model_root.join("manifest.json").is_file()
            && let Some(model_name) = config.model_root.file_name()
        {
            let env_candidate = std::env::var_os("MEMOWEAVE_MODELS_DIR")
                .map(|dir| PathBuf::from(dir).join(model_name));
            let local_appdata_candidate = std::env::var_os("LOCALAPPDATA")
                .map(|dir| PathBuf::from(dir).join("MemoWeave").join("models").join(model_name));
            for candidate in [env_candidate, local_appdata_candidate].into_iter().flatten() {
                if candidate.join("manifest.json").is_file() {
                    config.model_root = candidate;
                    break;
                }
            }
        }
        let manifest: ModelManifest = serde_json::from_slice(
            &std::fs::read(config.model_root.join("manifest.json"))
                .map_err(|_| InferenceError::NotReady("model manifest".into()))?,
        )
        .map_err(|_| InferenceError::NotReady("manifest JSON".into()))?;
        manifest
            .verify_files(&config.model_root)
            .map_err(|_| InferenceError::NotReady("model bytes/license mismatch".into()))?;
        let identity = manifest
            .identity()
            .map_err(|_| InferenceError::NotReady("model identity".into()))?;
        for path in [&config.python, &config.broker, &config.schema] {
            if !path.is_file() {
                return Err(InferenceError::NotReady("runtime installation".into()));
            }
        }
        if !config.site_packages.is_dir() {
            return Err(InferenceError::NotReady("local operators".into()));
        }
        Ok(Self {
            config,
            manifest,
            identity,
            host: Mutex::new(None),
            cpu_only: false,
        })
    }
    /// Dedicated background generation keeps the interactive local Agent's GPU
    /// allocation independent. Input/schema/lease gates remain identical.
    pub fn open_cpu(config: LocalProviderConfig) -> Result<Self, InferenceError> {
        let mut provider = Self::open(config)?;
        if provider.manifest.capability != Capability::StructuredGeneration {
            return Err(InferenceError::Rejected("cpu generation capability".into()));
        }
        provider.cpu_only = true;
        Ok(provider)
    }
    pub fn manifest(&self) -> &ModelManifest {
        &self.manifest
    }
    /// OPS calls this on idle or model-space changes; no plaintext input is cached here.
    pub fn unload(&self) {
        if let Ok(mut host) = self.host.lock() {
            host.take();
        }
    }
    pub fn infer_checked(
        &self,
        request: &InferenceRequest,
        cancel: &AtomicBool,
        eligible: impl Fn() -> bool,
    ) -> Result<InferenceResult, InferenceError> {
        self.validate_request(request)?;
        let mut bytes = serde_json::to_vec(request)
            .map_err(|_| InferenceError::Rejected("request encoding".into()))?;
        bytes.push(b'\n');
        if bytes.len() > INPUT_LIMIT {
            return Err(InferenceError::Rejected("request byte limit".into()));
        }
        let started = Instant::now();
        let mut locked = loop {
            self.check_live(started, cancel, &eligible)?;
            match self.host.try_lock() {
                Ok(value) => break value,
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(_) => return Err(InferenceError::Worker("adapter state".into())),
            }
        };
        if locked.is_none() {
            *locked = Some(Host::start(
                &self.config,
                &self.manifest,
                &self.identity,
                self.cpu_only,
            )?);
        }
        let result = (|| {
            let host = locked.as_mut().expect("host exists");
            let mut sent = false;
            loop {
                self.check_live(started, cancel, &eligible)?;
                if host.ready && !sent {
                    host.input
                        .as_ref()
                        .ok_or_else(|| InferenceError::Worker("closed input".into()))?
                        .send(std::mem::take(&mut bytes))
                        .map_err(|_| InferenceError::Worker("worker input".into()))?;
                    sent = true;
                }
                match host.output.recv_timeout(Duration::from_millis(20)) {
                    Ok(Ok(value)) => match value["type"].as_str() {
                        Some("progress") => (),
                        Some("ready")
                            if !host.ready
                                && value["model_identity"] == self.identity
                                && value["isolation"] == "windows_appcontainer" =>
                        {
                            host.ready = true
                        }
                        Some("result")
                            if sent
                                && value["schema_valid"] == true
                                && value["semantic_adoption"] == "unreviewed" =>
                        {
                            let result: InferenceResult =
                                serde_json::from_value(value["result"].clone())
                                    .map_err(|_| InferenceError::Worker("result schema".into()))?;
                            self.validate_result(request, &result)?;
                            self.check_live(started, cancel, &eligible)?;
                            return Ok(result);
                        }
                        Some("error") => {
                            // Closed operator error classes aid diagnosis without
                            // propagating native exception text or source data.
                            let code = match value["code"].as_str() {
                                Some("ValidationError") => "schema_validation",
                                Some("SchemaError") => "invalid_output_schema",
                                Some("ValueError") => "operator_value",
                                Some("TimeoutExpired") => "operator_timeout",
                                Some("MemoryError") => "operator_memory",
                                _ => "operator_unspecified",
                            };
                            let code = match value["detail"].as_str() {
                                Some("wrong_model") => "wrong_model",
                                Some("structured_limit") => "structured_limit",
                                Some("output_limit") => "output_limit",
                                Some("native_inference_failed") => "native_inference_failed",
                                Some("invalid_model_json") => "invalid_model_json",
                                Some("cuda_out_of_memory") => "cuda_out_of_memory",
                                _ => code,
                            };
                            eprintln!(
                                "local_model_operator_failed code={code} native_exit={:?}",
                                value["native_exit"].as_i64()
                            );
                            return Err(InferenceError::Rejected(format!(
                                "local input/operator rejected:{code}"
                            )));
                        }
                        _ => return Err(InferenceError::Worker("worker protocol".into())),
                    },
                    Ok(Err(code)) => return Err(InferenceError::Worker(code)),
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(InferenceError::Worker("worker exited".into()));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if host
                            .child
                            .try_wait()
                            .map_err(|_| InferenceError::Worker("worker status".into()))?
                            .is_some()
                        {
                            return Err(InferenceError::Worker("worker exited".into()));
                        }
                    }
                }
            }
        })();
        if result.is_err() {
            locked.take();
        }
        result
    }
    fn check_live(
        &self,
        started: Instant,
        cancel: &AtomicBool,
        eligible: &impl Fn() -> bool,
    ) -> Result<(), InferenceError> {
        if cancel.load(Ordering::Acquire) {
            return Err(InferenceError::Cancelled);
        }
        if !eligible() {
            return Err(InferenceError::Rejected(
                "source eligibility changed".into(),
            ));
        }
        if started.elapsed() >= self.config.timeout {
            return Err(InferenceError::Worker("timeout".into()));
        }
        Ok(())
    }
    fn validate_request(&self, r: &InferenceRequest) -> Result<(), InferenceError> {
        let invalid = || InferenceError::Rejected("request contract".into());
        if r.schema_version != 1
            || r.capability != self.manifest.capability
            || r.model_identity != self.identity
            || r.input_revision.number == 0
            || r.input_revision.number > MAX_WIRE_INTEGER
        {
            return Err(invalid());
        }
        r.epochs.validate().map_err(|_| invalid())?;
        r.source.validate().map_err(|_| invalid())?;
        let matches = matches!(
            (&r.capability, &r.input),
            (
                Capability::Vad | Capability::Asr | Capability::Speaker,
                InferenceInput::Audio {
                    sample_rate: 16000,
                    channels: 1,
                    ..
                }
            ) | (Capability::Ocr, InferenceInput::Image { .. })
                | (Capability::Embedding, InferenceInput::TextBatch { .. })
                | (
                    Capability::StructuredGeneration,
                    InferenceInput::StructuredText { .. }
                )
        );
        if !matches {
            return Err(invalid());
        }
        if let InferenceInput::StructuredText {
            text,
            output_schema,
        } = &r.input
            && (text.len() > 24576
                || output_schema.to_string().len() > 65536
                || !local_schema(output_schema, 0))
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn validate_result(
        &self,
        r: &InferenceRequest,
        value: &InferenceResult,
    ) -> Result<(), InferenceError> {
        let invalid = || InferenceError::Worker("result contract".into());
        if value.request_id != r.request_id
            || value.model_identity != r.model_identity
            || value.input_revision != r.input_revision
            || value.epochs != r.epochs
            || value.use_scope != r.use_scope
        {
            return Err(invalid());
        }
        let unit = |v: &Vec<f32>, d: usize| {
            v.len() == d
                && v.iter().all(|x| x.is_finite())
                && (v.iter().map(|x| x * x).sum::<f32>().sqrt() - 1.0).abs() < 0.001
        };
        let valid = match (&r.capability, &r.input, &value.output) {
            (
                Capability::Vad,
                _,
                InferenceOutput::Vad {
                    segments,
                    covered_samples,
                },
            ) => segments
                .iter()
                .all(|s| s.start_sample < s.end_sample && s.end_sample <= *covered_samples),
            (Capability::Asr, _, InferenceOutput::Asr { segments }) => segments.iter().all(|s| {
                s.start_ms <= s.end_ms
                    && s.confidence
                        .is_none_or(|v| v.is_finite() && (0.0..=1.0).contains(&v))
            }),
            (
                Capability::Speaker,
                _,
                InferenceOutput::Speaker {
                    vector, dimension, ..
                },
            ) => {
                Some(*dimension) == self.manifest.output_dimension
                    && unit(vector, *dimension as usize)
            }
            (
                Capability::Embedding,
                InferenceInput::TextBatch { texts, .. },
                InferenceOutput::Embedding {
                    vectors,
                    dimension,
                    token_counts,
                },
            ) => {
                Some(*dimension) == self.manifest.output_dimension
                    && vectors.len() == texts.len()
                    && token_counts.len() == texts.len()
                    && vectors.iter().all(|v| unit(v, *dimension as usize))
            }
            (
                Capability::Ocr,
                _,
                InferenceOutput::Ocr {
                    lines,
                    image_width,
                    image_height,
                },
            ) => {
                *image_width > 0
                    && *image_height > 0
                    && lines.iter().all(|l| {
                        l.score.is_finite()
                            && (0.0..=1.0).contains(&l.score)
                            && l.quadrilateral
                                .iter()
                                .all(|p| p.iter().all(|x| x.is_finite()))
                    })
            }
            (Capability::StructuredGeneration, _, InferenceOutput::StructuredGeneration { .. }) => {
                true
            }
            _ => false,
        };
        if !valid {
            return Err(invalid());
        }
        Ok(())
    }
}
fn local_schema(value: &Value, depth: u32) -> bool {
    if depth > 64 {
        return false;
    }
    match value {
        Value::Object(map) => map.iter().all(|(key, value)| {
            (key != "$ref" || value.as_str().is_some_and(|s| s.starts_with("#/")))
                && local_schema(value, depth + 1)
        }),
        Value::Array(values) => values.iter().all(|v| local_schema(v, depth + 1)),
        _ => true,
    }
}
impl ModelProvider for LocalProvider {
    fn capability(&self) -> Capability {
        self.manifest.capability
    }
    fn model_identity(&self) -> &str {
        &self.identity
    }
    fn infer(&self, request: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        self.infer_checked(request, &AtomicBool::new(false), || true)
    }
}

pub fn config_for_install(root: &Path, python: PathBuf, model: &str) -> LocalProviderConfig {
    // canonicalize() produces a verbatim Win32 prefix. The native llama
    // executable/current-directory combination rejects that prefix; preserve
    // the same canonical installation using its ordinary absolute spelling.
    // Do not rewrite device/GLOBALROOT paths or lossy Unicode conversions.
    #[cfg(windows)]
    let compatible;
    #[cfg(windows)]
    let root = {
        compatible = root.to_str().and_then(|path| {
            if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
                Some(PathBuf::from(format!(r"\\{unc}")))
            } else if let Some(drive) = path.strip_prefix(r"\\?\") {
                let b = drive.as_bytes();
                (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\')
                    .then(|| PathBuf::from(drive))
            } else {
                None
            }
        });
        compatible.as_deref().unwrap_or(root)
    };
    LocalProviderConfig {
        python,
        broker: root.join("workers/inference/host/broker.py"),
        site_packages: root.join(".venv/Lib/site-packages"),
        schema: root.join("specs/models/inference.schema.json"),
        model_root: root.join("data/models").join(model),
        memory_mb: if model == "understanding" { 6144 } else { 1900 },
        timeout: Duration::from_secs(120),
    }
}
