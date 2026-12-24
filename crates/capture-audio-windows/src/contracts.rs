use memoweave_domain::{BootId, DeviceId, Epochs, RunId, SourceRef, TimeMark};
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("audio source is not currently authorized")]
    Denied,
    #[error("audio device is unavailable")]
    MissingDevice,
    #[error("audio endpoint is busy or exclusively held")]
    DeviceBusy,
    #[error("Windows microphone privacy permission denied")]
    PermissionDenied,
    #[error("selected process has ended or its identity changed")]
    ProcessEnded,
    #[error("audio device was invalidated")]
    DeviceInvalidated,
    #[error("audio format is unsupported")]
    UnsupportedFormat,
    #[error("audio activation did not complete")]
    ActivationTimeout,
    #[error("audio platform operation failed ({0:#010x})")]
    Platform(i32),
    #[error("invalid audio capture request")]
    Invalid,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AudioRoute {
    Microphone {
        endpoint_id: String,
    },
    /// Includes all sound on this endpoint. A window-only grant never permits it.
    SystemMix {
        endpoint_id: String,
    },
    ProcessTree {
        process_id: u32,
        process_created_100ns: String,
    },
}
impl AudioRoute {
    pub fn validate(&self) -> Result<(), AudioError> {
        match self {
            Self::Microphone { endpoint_id } | Self::SystemMix { endpoint_id }
                if endpoint_id.is_empty()
                    || endpoint_id.len() > 2048
                    || endpoint_id.contains('\0') =>
            {
                Err(AudioError::Invalid)
            }
            Self::ProcessTree {
                process_id,
                process_created_100ns,
            } if *process_id == 0
                || process_created_100ns
                    .parse::<u64>()
                    .ok()
                    .is_none_or(|n| n == 0) =>
            {
                Err(AudioError::Invalid)
            }
            _ => Ok(()),
        }
    }
}
pub type CaptureGate = Arc<dyn Fn(&AudioRoute) -> bool + Send + Sync>;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OriginalAudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub floating_point: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AudioChunkMetadata {
    pub schema_version: u32,
    pub source: SourceRef,
    pub route: AudioRoute,
    pub format: OriginalAudioFormat,
    pub original_start_frame: u64,
    pub original_frames: u32,
    pub model_start_sample: u64,
    pub model_samples: u32,
    pub captured_at: TimeMark,
    pub device_id: DeviceId,
    pub boot_id: BootId,
    pub elapsed_ms: u64,
    pub use_scope: UseScope,
    pub run_id: Option<RunId>,
    pub epochs: Epochs,
    pub gap_before_frames: u64,
    pub silent: bool,
    pub timestamp_reliable: bool,
    pub clipped_samples: u64,
}
pub struct AudioPacket {
    pub format: OriginalAudioFormat,
    pub samples: Zeroizing<Vec<f32>>,
    pub frames: u32,
    pub device_position: u64,
    pub qpc_100ns: Option<u64>,
    pub discontinuity: bool,
    pub silent: bool,
    pub clipped_samples: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FramePositionBasis {
    DeviceFramePosition,
    /// Process-loopback on the tested Windows build returns raw device_position=0 for every packet.
    QpcRelativeRoundedFrames,
}
