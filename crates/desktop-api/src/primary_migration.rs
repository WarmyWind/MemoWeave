use memoweave_domain::{DeviceId, RunId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PrimaryTransferCode(pub String);

impl std::fmt::Debug for PrimaryTransferCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PrimaryTransferCode")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimaryExchangeStep {
    RequestControls,
    WaitingForRequest,
    WriteControls,
    WaitingForControls,
    ConfirmReceiver,
    WaitingForStopRequest,
    StopSource,
    WaitingForReceipt,
    SourceStopped,
    PrepareReceiver,
    PublishReceiver,
    ReceiverPublished,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PrimaryMigrationCommand {
    Status,
    Enter,
    Leave,
    Create { backup_id: RunId },
    Open { code: PrimaryTransferCode },
    Advance { step: PrimaryExchangeStep },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrimaryExchangeProgress {
    pub step: PrimaryExchangeStep,
    pub archive: RunId,
    pub source: DeviceId,
    pub destination: Option<DeviceId>,
    pub objects: usize,
    pub originals: usize,
    pub prepared_sources: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrimaryMigrationView {
    pub active: bool,
    pub backups: Vec<PrimaryBackupChoice>,
    pub folder_name: Option<String>,
    pub progress: Option<PrimaryExchangeProgress>,
    pub code: Option<PrimaryTransferCode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrimaryBackupChoice {
    pub backup_id: RunId,
    pub created_at: String,
    pub source_count: u32,
    pub original_count: u32,
}
