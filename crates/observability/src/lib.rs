//! Closed technical metadata, bounded in-memory intake and explicit local-only persistence.
//! Business content and arbitrary error strings have no representable field here.
use memoweave_domain::{
    ErrorCode, EventId, JobId, MAX_WIRE_INTEGER, RevisionId, RunId, SourceRef, Validate,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
pub enum Module {
    FND,
    STO,
    POL,
    WAC,
    AND,
    SYN,
    SPC,
    IDN,
    SCR,
    ING,
    UND,
    MEM,
    TSK,
    RET,
    PRC,
    RPT,
    EXE,
    LIF,
    UIW,
    MDL,
    OPS,
    VAL,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Capture,
    Encode,
    Transfer,
    Ingest,
    Model,
    Proposal,
    Commit,
    Retrieve,
    Execute,
    Verify,
    Cleanup,
    Control,
    Startup,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResultKind {
    Started,
    Returned,
    Durable,
    Pending,
    Rejected,
    Cancelled,
    Unknown,
    Failed,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RouteClass {
    None,
    LocalModel,
    ExternalAgent,
    ModelDownload,
    AppUpdate,
    LanSync,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Links {
    pub source: Option<SourceRef>,
    pub job_id: Option<JobId>,
    pub proposal_id: Option<RevisionId>,
    pub retrieval_id: Option<RunId>,
    pub execution_id: Option<RunId>,
    pub event_id: Option<EventId>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Counters {
    pub captured_samples: u64,
    pub coverage_gap_ms: u64,
    pub backlog: u64,
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub stored_receipts: u64,
    pub processed_receipts: u64,
    pub rss_bytes: u64,
    pub cpu_micros: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TechnicalRecord {
    pub schema_version: u32,
    pub trace_id: RunId,
    pub span_id: RunId,
    pub parent_span_id: Option<RunId>,
    pub occurred_ms: i64,
    pub module: Module,
    pub phase: Phase,
    pub result: ResultKind,
    pub route: RouteClass,
    pub error_code: Option<ErrorCode>,
    pub duration_micros: u64,
    pub links: Links,
    pub counters: Counters,
}
impl TechnicalRecord {
    pub fn validate(&self) -> Result<(), TelemetryError> {
        let counters = &self.counters;
        if self.schema_version != 1
            || self.occurred_ms < 0
            || self.occurred_ms as u64 > MAX_WIRE_INTEGER
            || self.parent_span_id == Some(self.span_id)
            || [
                self.duration_micros,
                counters.captured_samples,
                counters.coverage_gap_ms,
                counters.backlog,
                counters.input_bytes,
                counters.output_bytes,
                counters.stored_receipts,
                counters.processed_receipts,
                counters.rss_bytes,
                counters.cpu_micros,
            ]
            .iter()
            .any(|n| *n > MAX_WIRE_INTEGER)
        {
            return Err(TelemetryError::Invalid);
        }
        if let Some(source) = &self.links.source {
            source.validate().map_err(|_| TelemetryError::Invalid)?;
        }
        Ok(())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, TelemetryError> {
        if bytes.len() > 4096 {
            return Err(TelemetryError::Invalid);
        }
        let record: Self = serde_json::from_slice(bytes).map_err(|_| TelemetryError::Invalid)?;
        record.validate()?;
        Ok(record)
    }
}
#[derive(Debug, thiserror::Error)]
pub enum TelemetryError {
    #[error("invalid technical metadata")]
    Invalid,
    #[error("local technical log unavailable")]
    Io,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Local,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Intake {
    Queued,
    Disabled,
    Dropped,
}
pub struct TechnicalLog {
    mode: Mode,
    queue: Mutex<VecDeque<TechnicalRecord>>,
    dropped: AtomicU64,
}
impl TechnicalLog {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            queue: Mutex::new(VecDeque::with_capacity(1024)),
            dropped: AtomicU64::new(0),
        }
    }
    /// Called on capture/model paths: never waits for disk, another producer or network.
    pub fn record(&self, record: TechnicalRecord) -> Result<Intake, TelemetryError> {
        record.validate()?;
        if self.mode == Mode::Off {
            return Ok(Intake::Disabled);
        }
        if let Ok(mut queue) = self.queue.try_lock()
            && queue.len() < 1024
        {
            queue.push_back(record);
            return Ok(Intake::Queued);
        }
        self.dropped.fetch_add(1, Ordering::Relaxed);
        Ok(Intake::Dropped)
    }
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
    /// Root schedules this away from perception. The root supplies its private technical-log directory.
    pub fn flush_local(&self, directory: &Path, now_ms: i64) -> Result<usize, TelemetryError> {
        if self.mode == Mode::Off {
            return Ok(0);
        }
        let date = chrono::DateTime::from_timestamp_millis(now_ms)
            .ok_or(TelemetryError::Invalid)?
            .date_naive();
        fs::create_dir_all(directory).map_err(|_| TelemetryError::Io)?;
        Self::clean(directory, date)?;
        let mut queue = self.queue.lock().map_err(|_| TelemetryError::Io)?;
        let mut written = 0;
        while let Some(record) = queue.front() {
            let record_date = chrono::DateTime::from_timestamp_millis(record.occurred_ms)
                .ok_or(TelemetryError::Invalid)?
                .date_naive();
            if record_date < date - chrono::Duration::days(30)
                || record_date > date + chrono::Duration::days(1)
            {
                queue.pop_front();
                self.dropped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let path = directory.join(format!("tech-{}.jsonl", record_date.format("%Y%m%d")));
            let bytes = serde_json::to_vec(record).map_err(|_| TelemetryError::Invalid)?;
            if bytes.len() > 4096 {
                return Err(TelemetryError::Invalid);
            }
            if fs::metadata(&path).map_or(0, |m| m.len()) + bytes.len() as u64 + 1 > 1024 * 1024 {
                queue.pop_front();
                self.dropped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let mut file = OpenOptions::new()
                .append(true)
                .create(true)
                .open(path)
                .map_err(|_| TelemetryError::Io)?;
            file.write_all(&bytes)
                .and_then(|_| file.write_all(b"\n"))
                .map_err(|_| TelemetryError::Io)?;
            queue.pop_front();
            written += 1;
        }
        Ok(written)
    }
    fn clean(directory: &Path, now: chrono::NaiveDate) -> Result<(), TelemetryError> {
        for entry in fs::read_dir(directory).map_err(|_| TelemetryError::Io)? {
            let entry = entry.map_err(|_| TelemetryError::Io)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(date) = name
                .strip_prefix("tech-")
                .and_then(|s| s.strip_suffix(".jsonl"))
                .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y%m%d").ok())
            else {
                continue;
            };
            if date < now - chrono::Duration::days(30)
                && entry.file_type().map_err(|_| TelemetryError::Io)?.is_file()
            {
                fs::remove_file(entry.path()).map_err(|_| TelemetryError::Io)?;
            }
        }
        Ok(())
    }
}
