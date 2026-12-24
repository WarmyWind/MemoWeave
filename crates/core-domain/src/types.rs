//! Versioned values shared by modules. Validation never invents missing time or identity.
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use uuid::Uuid;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("{path}: {code}")]
pub struct ValidationError {
    pub path: String,
    pub code: &'static str,
}

impl ValidationError {
    pub fn new(path: impl Into<String>, code: &'static str) -> Self {
        Self {
            path: path.into(),
            code,
        }
    }
}

pub trait Validate {
    fn validate(&self) -> Result<(), ValidationError>;
}

/// Largest integer all supported JSON clients can represent without precision loss.
pub const MAX_WIRE_INTEGER: u64 = 9_007_199_254_740_991;

fn checked_integer(value: u64, path: &str) -> Result<(), ValidationError> {
    if value > MAX_WIRE_INTEGER {
        Err(ValidationError::new(path, "unsafe_integer"))
    } else {
        Ok(())
    }
}

fn zone_schema(_: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
    serde_json::from_value(serde_json::json!({"type":"string","enum":chrono_tz::TZ_VARIANTS.iter().map(|v|v.name()).collect::<Vec<_>>() })).unwrap()
}

fn event_type_schema(_: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
    serde_json::from_value(serde_json::json!({"type":"string","minLength":3,"maxLength":128,"pattern":"^[a-z][a-z0-9_]*(\\.[a-z][a-z0-9_]*)+$"})).unwrap()
}

fn object_schema(_: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
    serde_json::from_value(serde_json::json!({"type":"object"})).unwrap()
}

macro_rules! id {
    ($($name:ident),+ $(,)?) => {$ (
        #[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "Uuid", into = "Uuid")]
        pub struct $name(Uuid);
        impl JsonSchema for $name {
            fn schema_name() -> String { stringify!($name).into() }
            fn json_schema(_: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
                serde_json::from_value(serde_json::json!({"type":"string","format":"uuid","not":{"const":"00000000-0000-0000-0000-000000000000"}})).unwrap()
            }
        }
        impl $name {
            pub fn new() -> Self { Self(Uuid::new_v4()) }
            pub fn as_uuid(&self) -> Uuid { self.0 }
        }
        impl Default for $name { fn default() -> Self { Self::new() } }
        impl TryFrom<Uuid> for $name {
            type Error = &'static str;
            fn try_from(value: Uuid) -> Result<Self, Self::Error> {
                if value.is_nil() { Err("nil_id") } else { Ok(Self(value)) }
            }
        }
        impl From<$name> for Uuid { fn from(value: $name) -> Self { value.0 } }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.0.fmt(f) }
        }
    )+};
}

id!(
    DeviceId, StreamId, BootId, EventId, EntityId, RevisionId, RunId, GrantId, JobId
);

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SourceRef {
    pub device_id: DeviceId,
    pub stream_id: StreamId,
    /// Persistently increasing within a stream. Restarting a counter requires a new stream ID.
    #[schemars(range(max = 9_007_199_254_740_991u64))]
    pub sequence: u64,
}

impl Validate for SourceRef {
    fn validate(&self) -> Result<(), ValidationError> {
        checked_integer(self.sequence, "source.sequence")
    }
}

impl SourceRef {
    pub fn idempotency_key(&self) -> String {
        format!("{}:{}:{}", self.device_id, self.stream_id, self.sequence)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Epochs {
    #[schemars(range(min = 1, max = 9_007_199_254_740_991u64))]
    pub policy: u64,
    #[schemars(range(min = 1, max = 9_007_199_254_740_991u64))]
    pub deletion: u64,
}

impl Validate for Epochs {
    fn validate(&self) -> Result<(), ValidationError> {
        checked_integer(self.policy, "epochs.policy")?;
        checked_integer(self.deletion, "epochs.deletion")?;
        if self.policy == 0 {
            return Err(ValidationError::new("epochs.policy", "zero_epoch"));
        }
        if self.deletion == 0 {
            return Err(ValidationError::new("epochs.deletion", "zero_epoch"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct RevisionRef {
    pub entity_id: EntityId,
    pub revision_id: RevisionId,
    #[schemars(range(min = 1, max = 9_007_199_254_740_991u64))]
    pub number: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TimeMark {
    pub utc: DateTime<Utc>,
    /// Original IANA zone, retained even when the UTC instant is known.
    #[schemars(schema_with = "zone_schema")]
    pub original_timezone: String,
    /// Clock error bound, not a confidence score.
    #[schemars(range(max = 9_007_199_254_740_991u64))]
    pub uncertainty_ms: u64,
}

impl Validate for TimeMark {
    fn validate(&self) -> Result<(), ValidationError> {
        checked_integer(self.uncertainty_ms, "uncertainty_ms")?;
        self.original_timezone
            .parse::<chrono_tz::Tz>()
            .map_err(|_| ValidationError::new("original_timezone", "invalid_timezone"))?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TimeRange {
    pub start: TimeMark,
    pub end: TimeMark,
}

impl Validate for TimeRange {
    fn validate(&self) -> Result<(), ValidationError> {
        self.start.validate()?;
        self.end.validate()?;
        if self.start.utc > self.end.utc {
            return Err(ValidationError::new("end.utc", "reversed_interval"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OccurrenceTime {
    Known { at: TimeMark },
    Interval { range: TimeRange },
    Unknown { reason: UnknownTimeReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnknownTimeReason {
    NotProvided,
    UnreliableClock,
    ConflictingEvidence,
}

impl Validate for OccurrenceTime {
    fn validate(&self) -> Result<(), ValidationError> {
        match self {
            Self::Known { at } => at.validate(),
            Self::Interval { range } => range.validate(),
            Self::Unknown { .. } => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MonotonicStamp {
    pub device_id: DeviceId,
    pub boot_id: BootId,
    #[schemars(range(max = 9_007_199_254_740_991u64))]
    pub elapsed_ms: u64,
}

impl MonotonicStamp {
    /// A clock from another boot/device has no ordering relative to this clock.
    pub fn compare(&self, other: &Self) -> Option<Ordering> {
        (self.device_id == other.device_id && self.boot_id == other.boot_id)
            .then(|| self.elapsed_ms.cmp(&other.elapsed_ms))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TemporalContext {
    pub occurred: OccurrenceTime,
    pub captured_at: TimeMark,
    pub received_at: TimeMark,
    pub recorded_at: TimeMark,
    /// Fact validity is separate from observation/receipt time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid: Option<TimeRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monotonic: Option<MonotonicStamp>,
}

impl Validate for TemporalContext {
    fn validate(&self) -> Result<(), ValidationError> {
        self.occurred.validate()?;
        for (name, mark) in [
            ("captured_at", &self.captured_at),
            ("received_at", &self.received_at),
            ("recorded_at", &self.recorded_at),
        ] {
            mark.validate()
                .map_err(|e| ValidationError::new(format!("time.{name}.{}", e.path), e.code))?;
        }
        if let Some(valid) = &self.valid {
            valid.validate()?;
        }
        if let Some(mono) = &self.monotonic {
            checked_integer(mono.elapsed_ms, "time.monotonic.elapsed_ms")?;
        }
        // Receipt before capture is retained: unsynchronised device clocks are evidence, not rejected or repaired.
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Microphone,
    // Explicitly authorized render-endpoint or process-tree loopback, distinct from microphone input.
    SystemAudio,
    Screen,
    ImportedDocument,
    ImportedAudio,
    ImportedImage,
    UserCorrection,
    AgentArtifact,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EventEnvelope {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub event_id: EventId,
    pub source: SourceRef,
    pub source_kind: SourceKind,
    pub epochs: Epochs,
    pub time: TemporalContext,
    /// Namespaced event type. Its payload schema is owned by the producing module.
    #[schemars(schema_with = "event_type_schema")]
    pub event_type: String,
    #[schemars(schema_with = "object_schema")]
    pub payload: serde_json::Value,
}

impl Validate for EventEnvelope {
    fn validate(&self) -> Result<(), ValidationError> {
        if self.schema_version != crate::PROTOCOL_VERSION {
            return Err(ValidationError::new(
                "schema_version",
                "unsupported_version",
            ));
        }
        self.epochs.validate()?;
        self.source.validate()?;
        self.time.validate()?;
        let parts: Vec<_> = self.event_type.split('.').collect();
        if parts.len() < 2
            || self.event_type.len() > 128
            || parts.iter().any(|part| {
                !part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            })
        {
            return Err(ValidationError::new("event_type", "invalid_event_type"));
        }
        if !self.payload.is_object() {
            return Err(ValidationError::new("payload", "expected_object"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidInput,
    NotAuthorized,
    StaleEpoch,
    NotFound,
    SourceUnavailable,
    Cancelled,
    ResourceExhausted,
    DeadlineExceeded,
    Conflict,
    Unsupported,
    Internal,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DomainError {
    pub code: ErrorCode,
    pub message_key: String,
    pub retryable: bool,
    pub trace_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}
