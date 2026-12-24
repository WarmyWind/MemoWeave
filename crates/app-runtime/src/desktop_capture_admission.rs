//! A bounded native proof for exact audio/screen records and owned processing.
use crate::work_registry::WorkGate;
use memoweave_domain::SourceKind;
use memoweave_ingestion::*;
use memoweave_policy::{Stage, UseScope};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
pub(crate) struct CaptureAdmission {
    active: Mutex<BTreeMap<String, (String, WorkGate)>>,
    blocked: Arc<AtomicBool>,
    capture_paused: AtomicBool,
}
fn hash(record: &SourceRecord) -> Option<String> {
    let mut v = serde_json::to_value(record).ok()?;
    for key in ["revision", "availability", "processing", "lifecycle"] {
        v.as_object_mut()?.remove(key);
    }
    Some(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&v).ok()?)
    ))
}
impl CaptureAdmission {
    #[cfg(test)]
    pub fn new() -> Arc<Self> {
        Self::with_stop_signal(Arc::new(AtomicBool::new(false)))
    }
    pub fn with_stop_signal(blocked: Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            active: Mutex::new(BTreeMap::new()),
            blocked,
            capture_paused: AtomicBool::new(false),
        })
    }
    pub fn capture_allowed(&self) -> bool {
        !self.blocked.load(Ordering::Acquire) && !self.capture_paused.load(Ordering::Acquire)
    }
    pub fn set_capture_paused(&self, paused: bool) {
        self.capture_paused.store(paused, Ordering::Release);
    }
    pub fn capture_paused(&self) -> bool {
        self.capture_paused.load(Ordering::Acquire)
    }
    pub fn processing_allowed(&self) -> bool {
        !self.blocked.load(Ordering::Acquire)
    }
    pub fn allows(&self, record: &SourceRecord, stage: Stage) -> bool {
        self.processing_allowed()
            && (matches!(
                record.kind,
                SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::Screen
            ) || (stage == Stage::Parse && record.kind == SourceKind::ImportedAudio))
            && record.use_scope == UseScope::LongTerm
            && matches!(stage, Stage::Persist | Stage::Parse)
            && self.active.lock().is_ok_and(|a| {
                a.get(&record.source.idempotency_key())
                    .is_some_and(|(h, live)| hash(record).as_ref() == Some(h) && live())
            })
    }
    pub fn with_record<T>(
        &self,
        record: &SourceRecord,
        live: WorkGate,
        work: impl FnOnce() -> Result<T, memoweave_desktop::UiError>,
    ) -> Result<T, memoweave_desktop::UiError> {
        let failed =
            || memoweave_desktop::error("capture_input_changed", "当前采集片段或权限已变化。");
        let blocked = self.blocked.clone();
        let live: WorkGate = Arc::new(move || !blocked.load(Ordering::Acquire) && live());
        if !live() {
            return Err(failed());
        }
        let key = record.source.idempotency_key();
        let proof = hash(record).ok_or_else(failed)?;
        {
            let mut active = self.active.lock().map_err(|_| failed())?;
            if active.len() >= 64 || active.contains_key(&key) {
                return Err(failed());
            }
            active.insert(key.clone(), (proof, live));
        }
        struct Clear<'a>(&'a CaptureAdmission, String);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                if let Ok(mut active) = self.0.active.lock() {
                    active.remove(&self.1);
                }
            }
        }
        let _clear = Clear(self, key);
        work()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_domain::*;
    use memoweave_policy::{Channel, Resource};
    use std::sync::atomic::{AtomicBool, Ordering};
    #[test]
    fn capture_write_proof_is_exact_live_scoped_and_released_after_failure() {
        let admission = CaptureAdmission::new();
        let mut record = crate::question_source::record(
            "controlled proof bytes",
            DeviceId::new(),
            Resource {
                channel: Channel::SystemAudio,
                id: "test-only-route".into(),
            },
            RunId::new(),
            Epochs {
                policy: 1,
                deletion: 1,
            },
            TimeMark {
                utc: chrono::Utc::now(),
                original_timezone: "Asia/Shanghai".into(),
                uncertainty_ms: 0,
            },
            "proof",
        );
        record.kind = SourceKind::SystemAudio;
        record.use_scope = UseScope::LongTerm;
        record.purpose = ImportPurpose::Background;
        let open = Arc::new(AtomicBool::new(true));
        let flag = open.clone();
        assert!(!admission.allows(&record, Stage::Persist));
        let result: Result<(), _> = admission.with_record(
            &record,
            Arc::new(move || flag.load(Ordering::Acquire)),
            || {
                assert!(
                    admission.allows(&record, Stage::Persist)
                        && admission.allows(&record, Stage::Parse)
                );
                assert!(!admission.allows(&record, Stage::QueryDisplay));
                let mut changed = record.clone();
                changed.resource.id = "another-route".into();
                assert!(!admission.allows(&changed, Stage::Persist));
                changed = record.clone();
                changed.content_sha256 = "f".repeat(64);
                assert!(!admission.allows(&changed, Stage::Parse));
                changed = record.clone();
                changed.epochs.deletion += 1;
                assert!(!admission.allows(&changed, Stage::Persist));
                changed = record.clone();
                changed.use_scope = UseScope::RunOnly {
                    run_id: RunId::new(),
                };
                assert!(!admission.allows(&changed, Stage::Persist));
                open.store(false, Ordering::Release);
                assert!(!admission.allows(&record, Stage::Parse));
                Err(memoweave_desktop::error("controlled_abort", "test"))
            },
        );
        assert!(result.is_err());
        assert!(admission.active.lock().unwrap().is_empty());
        assert!(!admission.allows(&record, Stage::Persist));
    }
    #[test]
    fn global_stop_denies_an_already_admitted_record_even_if_parent_gate_stays_true() {
        let stopped = Arc::new(AtomicBool::new(false));
        let admission = CaptureAdmission::with_stop_signal(stopped.clone());
        let mut record = crate::question_source::record(
            "authored pending audio",
            DeviceId::new(),
            Resource {
                channel: Channel::SystemAudio,
                id: "controlled-stop-route".into(),
            },
            RunId::new(),
            Epochs {
                policy: 1,
                deletion: 1,
            },
            TimeMark {
                utc: chrono::Utc::now(),
                original_timezone: "Asia/Shanghai".into(),
                uncertainty_ms: 0,
            },
            "stop",
        );
        record.kind = SourceKind::SystemAudio;
        record.use_scope = UseScope::LongTerm;
        record.purpose = ImportPurpose::Background;
        admission
            .with_record(&record, Arc::new(|| true), || {
                assert!(admission.allows(&record, Stage::Persist));
                stopped.store(true, Ordering::Release);
                assert!(!admission.allows(&record, Stage::Persist));
                assert!(!admission.allows(&record, Stage::Parse));
                Ok(())
            })
            .unwrap();
        assert!(
            admission
                .with_record(&record, Arc::new(|| true), || Ok(()))
                .is_err()
        );
    }
    #[test]
    fn capture_pause_preserves_buffered_write_authority_but_emergency_stop_removes_it() {
        let stopped = Arc::new(AtomicBool::new(false));
        let admission = CaptureAdmission::with_stop_signal(stopped.clone());
        let mut record = crate::question_source::record(
            "authored buffered frame",
            DeviceId::new(),
            Resource {
                channel: Channel::Window,
                id: "controlled-visible-window".into(),
            },
            RunId::new(),
            Epochs {
                policy: 1,
                deletion: 1,
            },
            TimeMark {
                utc: chrono::Utc::now(),
                original_timezone: "Asia/Shanghai".into(),
                uncertainty_ms: 0,
            },
            "buffered",
        );
        record.kind = SourceKind::Screen;
        record.use_scope = UseScope::LongTerm;
        record.purpose = ImportPurpose::Background;
        admission
            .with_record(&record, Arc::new(|| true), || {
                assert!(admission.capture_allowed());
                admission.set_capture_paused(true);
                assert!(admission.capture_paused());
                assert!(!admission.capture_allowed());
                assert!(admission.processing_allowed());
                assert!(admission.allows(&record, Stage::Persist));
                assert!(admission.allows(&record, Stage::Parse));
                stopped.store(true, Ordering::Release);
                admission.set_capture_paused(false);
                assert!(
                    !admission.capture_allowed(),
                    "capture-only resume cannot clear emergency stop"
                );
                assert!(!admission.processing_allowed());
                assert!(!admission.allows(&record, Stage::Persist));
                Ok(())
            })
            .unwrap();
    }
}
