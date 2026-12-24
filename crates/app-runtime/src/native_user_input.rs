//! Source admission for an explicit native user action. No serialized caller
//! can select a resource, scope, source, authority gate, or model component.
use crate::{
    profile::LocalProfile,
    work_registry::{RootWorkRegistry, WorkGate},
};
use memoweave_desktop::{UiError, error};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_lifecycle::retention::*;
use memoweave_policy::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};
fn failed() -> UiError {
    error(
        "user_input_unavailable",
        "本次核对未能保存，请刷新资料后重试。",
    )
}

fn digest(record: &SourceRecord) -> Option<String> {
    let mut value = serde_json::to_value(record).ok()?;
    for k in ["revision", "availability", "processing", "lifecycle"] {
        value.as_object_mut()?.remove(k);
    }
    Some(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).ok()?)
    ))
}
pub(crate) struct UserInputAdmission {
    active: Mutex<Option<(String, WorkGate)>>,
}
impl UserInputAdmission {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            active: Mutex::new(None),
        })
    }
    pub fn allows(&self, record: &SourceRecord, stage: Stage) -> bool {
        record.kind == SourceKind::UserCorrection
            && record.use_scope == UseScope::LongTerm
            && matches!(stage, Stage::Persist | Stage::Parse)
            && self.active.lock().is_ok_and(|s| {
                s.as_ref()
                    .is_some_and(|(h, live)| digest(record).as_ref() == Some(h) && live())
            })
    }
    fn with_record<T>(
        &self,
        record: &SourceRecord,
        live: WorkGate,
        work: impl FnOnce() -> Result<T, UiError>,
    ) -> Result<T, UiError> {
        if !live() {
            return Err(failed());
        }
        let hash = digest(record).ok_or_else(failed)?;
        {
            let mut active = self.active.lock().map_err(|_| failed())?;
            if active.is_some() {
                return Err(failed());
            }
            *active = Some((hash, live));
        }
        struct Clear<'a>(&'a UserInputAdmission);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                if let Ok(mut active) = self.0.active.lock() {
                    *active = None;
                }
            }
        }
        let _clear = Clear(self);
        work()
    }
}
pub(crate) struct NativeUserInputs {
    profile: Arc<LocalProfile>,
    sources: Arc<SourceStore>,
    works: Arc<RootWorkRegistry>,
    admission: Arc<UserInputAdmission>,
    serial: Mutex<()>,
}
impl NativeUserInputs {
    pub fn new(
        profile: Arc<LocalProfile>,
        sources: Arc<SourceStore>,
        works: Arc<RootWorkRegistry>,
        admission: Arc<UserInputAdmission>,
    ) -> Arc<Self> {
        Arc::new(Self {
            profile,
            sources,
            works,
            admission,
            serial: Mutex::new(()),
        })
    }
    /// The body is generated from the post-CAS processing epochs by the trusted
    /// native action, not accepted as arbitrary model/user supplied evidence.
    pub fn publish(
        &self,
        label: &str,
        expected_policy: u64,
        body: impl FnOnce(&Epochs) -> String,
    ) -> Result<(EvidenceRef, Epochs), UiError> {
        self.publish_linked(label, expected_policy, vec![], body)
    }

    pub(crate) fn publish_linked(
        &self,
        label: &str,
        expected_policy: u64,
        extensions: Vec<RepresentationExtension>,
        body: impl FnOnce(&Epochs) -> String,
    ) -> Result<(EvidenceRef, Epochs), UiError> {
        let _serial = self.serial.try_lock().map_err(|_| failed())?;
        if !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(failed());
        }
        let policy = self.profile.policy();
        let snapshot = policy.snapshot().map_err(|_| failed())?;
        if snapshot.epochs.policy != expected_policy {
            return Err(failed());
        }
        let stream = StreamId::new();
        let resource = Resource {
            channel: Channel::TextInput,
            id: format!("root-user-action:{stream}"),
        };
        let at = crate::desktop_root::now();
        let mut grants = snapshot.grants;
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: BTreeSet::from([resource.clone()]),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at: Some(at.utc + chrono::Duration::days(180)),
            revoked: false,
        });
        crate::agent_background::extend(&mut grants, &resource);
        let epochs = policy
            .replace_grants(expected_policy, grants, "explicit-native-user-action")
            .map_err(|_| failed())?;
        let text = body(&epochs);
        if text.is_empty() || text.len() > 16384 {
            return Err(failed());
        }
        let mut record = crate::question_source::record(
            &text,
            self.profile.identity().device,
            resource,
            RunId::new(),
            epochs.clone(),
            at.clone(),
            label,
        );
        record.source.stream_id = stream;
        record.use_scope = UseScope::LongTerm;
        record.purpose = ImportPurpose::Background;
        self.profile
            .retention()
            .register_batch(
                vec![
                    RetentionRegistration {
                        key: crate::desktop_root::text_retention_key(&record.source),
                        owner: "ING".into(),
                        class: RetentionClass::WorkText,
                        anchor_ms: at.utc.timestamp_millis(),
                        explicit_until_ms: None,
                        sources: vec![record.source.clone()],
                        derived_keys: vec![],
                    },
                    RetentionRegistration {
                        key: crate::desktop_root::binary_retention_key(&record.source),
                        owner: "ING".into(),
                        class: RetentionClass::FixedOriginal,
                        anchor_ms: at.utc.timestamp_millis(),
                        explicit_until_ms: Some(at.utc.timestamp_millis() + 180 * 86400000i64),
                        sources: vec![record.source.clone()],
                        derived_keys: vec![],
                    },
                ],
                epochs.clone(),
            )
            .map_err(|_| failed())?;
        let profile = self.profile.clone();
        let stamp = policy.cache_stamp().map_err(|_| failed())?;
        let live: WorkGate = Arc::new(move || {
            profile.memory_allowed(Stage::Persist)
                && profile.memory_allowed(Stage::QueryDisplay)
                && profile.policy().cache_is_current(&stamp)
        });
        let reference = self
            .works
            .execute(UseScope::LongTerm, live, |work| {
                let allowed = work.clone();
                let live: WorkGate = Arc::new(move || allowed.is_live());
                self.admission.with_record(&record, live, || {
                    crate::question_source::publish_linked(
                        &self.sources,
                        record.clone(),
                        &text,
                        extensions,
                        &|_| Ok(()),
                        &|| work.is_live(),
                    )
                })
            })
            .map_err(|_| failed())??;
        Ok((reference, epochs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[test]
    fn only_the_exact_live_native_user_record_can_write_and_mutable_revision_is_not_new_authority()
    {
        let admission = UserInputAdmission::new();
        let mut record = crate::question_source::record(
            "explicit controlled action",
            DeviceId::new(),
            Resource {
                channel: Channel::TextInput,
                id: "native-test-only".into(),
            },
            RunId::new(),
            Epochs {
                policy: 1,
                deletion: 1,
            },
            crate::desktop_root::now(),
            "test",
        );
        record.use_scope = UseScope::LongTerm;
        record.purpose = ImportPurpose::Background;
        assert!(!admission.allows(&record, Stage::Persist));
        let live = Arc::new(AtomicBool::new(true));
        let current = live.clone();
        admission
            .with_record(
                &record,
                Arc::new(move || current.load(Ordering::Acquire)),
                || {
                    assert!(
                        admission.allows(&record, Stage::Persist)
                            && admission.allows(&record, Stage::Parse)
                    );
                    assert!(!admission.allows(&record, Stage::QueryDisplay));
                    let mut changed = record.clone();
                    changed.revision.number += 1;
                    assert!(admission.allows(&changed, Stage::Parse));
                    changed = record.clone();
                    changed.epochs.policy += 1;
                    assert!(!admission.allows(&changed, Stage::Persist));
                    changed = record.clone();
                    changed.content_sha256 = "f".repeat(64);
                    assert!(!admission.allows(&changed, Stage::Persist));
                    changed = record.clone();
                    changed.resource.id = "another".into();
                    assert!(!admission.allows(&changed, Stage::Persist));
                    live.store(false, Ordering::Release);
                    assert!(!admission.allows(&record, Stage::Parse));
                    Ok(())
                },
            )
            .unwrap();
        assert!(!admission.allows(&record, Stage::Persist));
        assert!(admission.active.lock().unwrap().is_none());
    }
}
