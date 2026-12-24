//! Session attachments join the existing durable ING admission/recovery path.
use crate::{desktop_imports::DesktopImports, native_import::SelectedImport};
use memoweave_desktop::{UiError, error};
use memoweave_domain::*;
use memoweave_ingestion::{
    SourceRecord, batch_jobs::BatchItemState, import_selection::*,
};
#[cfg(test)]
pub(super) type SessionImportHook = std::sync::Arc<dyn Fn(&str) + Send + Sync>;
impl DesktopImports {
    pub(super) fn begin_session_activity(
        &self,
        id: RunId,
        file: &SelectedImport,
        record: &SourceRecord,
    ) -> Result<(), UiError> {
        let format = serde_json::to_value(file.format())
            .map_err(|_| error("import_failed", "资料格式无法核对。"))?
            .as_str()
            .ok_or_else(|| error("import_failed", "资料格式无法核对。"))?
            .to_owned();
        let selection = BatchSelection {
            id,
            files: vec![BatchFileSelection {
                id,
                name: file.name().into(),
                bytes: file.bytes().len() as u64,
                format,
                sha256: file.sha256().into(),
                modified_at: file.modified_at.clone(),
                aliases: vec![],
            }],
            candidate_files: 1,
            duplicate_files: 0,
            issues: vec![],
            truncated: false,
            total_bytes: file.bytes().len() as u64,
            expires_in_seconds: 600,
        };
        self.batches
            .begin(
                &selection,
                std::slice::from_ref(&record.source),
                record.purpose.clone(),
                record.epochs.clone(),
                record.time.recorded_at.utc.timestamp_millis(),
            )
            .map_err(|_| error("import_failed", "资料导入记录未能保存，请重试。"))?;
        Ok(())
    }
    pub(super) fn start_session_activity(&self, id: RunId) -> Result<(), UiError> {
        for (from, to) in [
            (BatchItemState::AwaitingBytes, BatchItemState::Queued),
            (BatchItemState::Queued, BatchItemState::Running),
        ] {
            let batch = self
                .batches
                .get(id)
                .map_err(|_| error("import_failed", "资料导入记录未能核对。"))?;
            self.batches
                .transition(&batch, id, from, to, None)
                .map_err(|_| error("import_failed", "资料导入记录未能更新。"))?;
        }
        Ok(())
    }
    pub(super) fn session_import_stage(&self, stage: &str) {
        let _ = stage;
        #[cfg(test)]
        if let Ok(hook) = self.session_import_hook.lock()
            && let Some(hook) = hook.as_ref()
        {
            hook(stage);
        }
    }
}
