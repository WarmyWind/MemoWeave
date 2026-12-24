//! Repair terminal native source receipts that predate durable action journaling.
//! The original selection/action ID is unknown; the derived ID identifies a receipt.
use super::*;
use crate::{ProcessingState, SourceLifecycle, SourceRecord, SourceStore};
use memoweave_policy::UseScope;

pub(super) fn recovered_receipt_id(source: &SourceRef) -> RunId {
    let hash = Sha256::digest(format!("MemoWeave/recovered-native-receipt/v1/{}", source.idempotency_key()).as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&hash[..16]);
    bytes[6] = (bytes[6] & 15) | 128;
    bytes[8] = (bytes[8] & 63) | 128;
    RunId::try_from(uuid::Uuid::from_bytes(bytes)).expect("nonzero version-eight receipt ID")
}
impl BatchJobs {
    /// Bounded metadata repair; never accepts bytes, parses, infers or grants access.
    pub fn recover_native_receipts(&self, sources: &SourceStore, epochs: &Epochs, allowed: impl Fn(&SourceRecord) -> bool) -> Result<u32, IngestionError> {
        if !(self.gate)(epochs) { return Ok(0); }
        let rows = self.reader.query(|c| c.query_map(
            "SELECT s.current_json FROM ing_sources s LEFT JOIN ing_import_batch_items i ON i.source_key=s.source_key WHERE i.source_key IS NULL ORDER BY s.recorded_ms,s.source_key LIMIT 64", [], |r| r.get::<_, String>(0))).map_err(failed)?;
        let mut recovered = 0;
        for raw in rows {
            let stored: SourceRecord = decode(&raw)?;
            if stored.use_scope != UseScope::LongTerm || stored.lifecycle != SourceLifecycle::Active
                || !stored.resource.id.starts_with("root-import-")
                || !matches!(stored.kind, SourceKind::ImportedDocument | SourceKind::ImportedAudio | SourceKind::ImportedImage)
                || !matches!(stored.purpose, ImportPurpose::Background | ImportPurpose::Template)
                || !matches!(stored.processing, ProcessingState::Parsed | ProcessingState::PartiallyParsed | ProcessingState::MemoryPending | ProcessingState::Understood | ProcessingState::Failed)
                || !allowed(&stored) { continue; }
            let record = match sources.current(&stored.source, &UseScope::LongTerm) {
                Ok(record) if record.revision == stored.revision => record,
                _ => continue,
            };
            let format = match record.mime_type.as_str() {
                "text/plain" => "txt", "text/markdown" => "markdown", "application/pdf" => "pdf",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
                "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
                "image/png" => "png", "image/jpeg" => "jpeg", "audio/wav" => "wav", "audio/mpeg" => "mp3", "audio/flac" => "flac", "audio/ogg" => "ogg_opus", _ => continue,
            };
            let id = recovered_receipt_id(&record.source);
            let metadata = BatchFileSelection { id, name: record.display_name.clone(), bytes: record.content_bytes,
                format: format.into(), sha256: record.content_sha256.clone(), modified_at: None, aliases: vec![] };
            let state = match record.processing { ProcessingState::Failed => "failed", ProcessingState::PartiallyParsed => "partial", _ => "parsed" };
            let body = serde_json::json!({"source":record.source,"revision":record.revision,"receipt_recovered":true});
            let spec = CommandSpec { idempotency_key: format!("ing:receipt-recovery:{id}:v1"),
                input_hash: format!("{:x}", Sha256::digest(body.to_string())), epochs: epochs.clone(), compare_and_swap: vec![] };
            let receipt = self.writer.command(&spec, || {
                if (self.gate)(epochs) && allowed(&record) && sources.current(&record.source, &UseScope::LongTerm).is_ok_and(|s| s.revision == record.revision) { Ok(()) }
                else { Err(StorageError::Rejected("receipt_recovery_revoked".into())) }
            }, |tx| {
                let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM ing_import_batch_items WHERE source_key=?1)", [record.source.idempotency_key()], |r| r.get(0))?;
                if exists { return Ok(serde_json::json!(false)); }
                let unchanged: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM ing_sources WHERE source_key=?1 AND current_json=?2)", rusqlite::params![record.source.idempotency_key(), raw], |r| r.get(0))?;
                if !unchanged { return Err(StorageError::Rejected("receipt_recovery_changed".into())); }
                tx.execute("INSERT INTO ing_import_batches VALUES(?1,1,?2,?3,1,?4,0)", rusqlite::params![id.to_string(),serde_json::to_string(epochs).unwrap(),serde_json::to_string(&record.purpose).unwrap(),record.time.recorded_at.utc.timestamp_millis()])?;
                tx.execute("INSERT INTO ing_import_batch_items(batch_id,item_id,ordinal,source_key,source_json,metadata_json,state) VALUES(?1,?1,0,?2,?3,?4,?5)", rusqlite::params![id.to_string(),record.source.idempotency_key(),serde_json::to_string(&record.source).unwrap(),serde_json::to_string(&metadata).unwrap(),state])?;
                Ok(serde_json::json!(true))
            }).map_err(failed)?;
            recovered += u32::from(!receipt.replayed && receipt.result.as_bool() == Some(true));
        }
        Ok(recovered)
    }
}
