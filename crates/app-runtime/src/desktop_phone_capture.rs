//! Phone capture permission and the native ING write scope.
use super::*;
use crate::{
    desktop_root::{binary_retention_key, text_retention_key},
    profile::memory_resource,
};
use memoweave_domain::{GrantId, SourceRef, TimeMark};
use memoweave_ingestion::SourceRecord;
use memoweave_lifecycle::retention::{RetentionClass, RetentionRegistration};
use memoweave_policy::{DataRoute, Grant, Permission, Resource, ScopeQuery, Stage, UseScope};
use memoweave_sync::{
    SourceManifest,
    transfers::{TransferPermit, phone_microphone},
};
use std::collections::BTreeSet;

pub(super) const PERSISTENT_LEASE_DAYS: i64 = 3650;
const PERSISTENT_REFRESH_THRESHOLD_DAYS: i64 = 365;

#[derive(Clone)]
pub(super) struct CaptureLease {
    pub generation: u64,
    pub until: chrono::DateTime<chrono::Utc>,
    pub persistent: bool,
}

impl PhoneControlState {
    fn scope(&self, resource: Resource, stage: Stage, epochs: &Epochs) -> bool {
        self.profile
            .policy()
            .decide(
                &ScopeQuery {
                    stage,
                    resource,
                    purpose: "work_memory".into(),
                    use_scope: UseScope::LongTerm,
                    route: DataRoute::LocalProcess,
                    epochs: epochs.clone(),
                },
                chrono::Utc::now(),
            )
            .is_ok_and(|decision| decision.allowed)
    }

    pub(super) fn has_persistent_perception_grant(
        grants: &[Grant],
        device: DeviceId,
    ) -> bool {
        let resource = phone_microphone(device);
        grants.iter().any(|g| {
            !g.revoked
                && g.permission == Permission::Perception
                && g.use_scope == UseScope::LongTerm
                && g.expires_at.is_none()
                && g.resources.contains(&resource)
                && g.purposes.contains("work_memory")
        })
    }

    pub(super) fn is_persistent_leased(&self, device: DeviceId, generation: u64) -> bool {
        let now = chrono::Utc::now();
        self.leases
            .lock()
            .ok()
            .and_then(|leases| {
                leases
                    .get(&device.to_string())
                    .map(|l| l.persistent && l.generation == generation && l.until > now)
            })
            .unwrap_or(false)
    }

    pub(super) fn hydrate_persistent_leases(&self) {
        if !self.admission.capture_allowed() || self.global.blocked() {
            return;
        }
        let Ok(paired) = self.trust.paired_devices() else {
            return;
        };
        if paired.is_empty() {
            return;
        }
        let Ok(snapshot) = self.profile.policy().snapshot() else {
            return;
        };
        if !self.scope(memory_resource(), Stage::Persist, &snapshot.epochs) {
            return;
        }
        let paused = self
            .paused_devices
            .lock()
            .map(|p| p.clone())
            .unwrap_or_default();
        let Ok(mut leases) = self.leases.lock() else {
            return;
        };
        let now = chrono::Utc::now();
        let horizon = now + chrono::Duration::days(PERSISTENT_LEASE_DAYS);
        for dev in paired {
            let key = dev.device_id.to_string();
            if paused.contains(&key) {
                continue;
            }
            if !Self::has_persistent_perception_grant(&snapshot.grants, dev.device_id) {
                continue;
            }
            let needs_insert = leases.get(&key).is_none_or(|cur| {
                cur.generation != dev.generation
                    || (cur.persistent
                        && cur.until < now + chrono::Duration::days(PERSISTENT_REFRESH_THRESHOLD_DAYS))
            });
            if needs_insert {
                leases.insert(
                    key,
                    CaptureLease {
                        generation: dev.generation,
                        until: horizon,
                        persistent: true,
                    },
                );
            }
        }
    }

    pub(super) fn ensure_persistent_lease_on_reconnect(&self, device: DeviceId, generation: u64) {
        if !self.admission.capture_allowed() || self.global.blocked() {
            return;
        }
        let key = device.to_string();
        if self
            .paused_devices
            .lock()
            .is_ok_and(|p| p.contains(&key))
        {
            return;
        }
        let now = chrono::Utc::now();
        if let Ok(mut leases) = self.leases.lock()
            && let Some(cur) = leases.get_mut(&key)
            && cur.generation == generation
            && cur.until > now
        {
            if cur.persistent
                && cur.until < now + chrono::Duration::days(PERSISTENT_REFRESH_THRESHOLD_DAYS)
            {
                cur.until = now + chrono::Duration::days(PERSISTENT_LEASE_DAYS);
            }
            return;
        }
        let Ok(snapshot) = self.profile.policy().snapshot() else {
            return;
        };
        if !self.scope(memory_resource(), Stage::Persist, &snapshot.epochs)
            || !Self::has_persistent_perception_grant(&snapshot.grants, device)
        {
            return;
        }
        if let Ok(mut leases) = self.leases.lock()
            && self.admission.capture_allowed()
            && self.trust.check(device, generation).is_ok()
        {
            leases.insert(
                key,
                CaptureLease {
                    generation,
                    until: now + chrono::Duration::days(PERSISTENT_LEASE_DAYS),
                    persistent: true,
                },
            );
        }
    }

    pub(super) fn auto_grant_persistent_capture(&self, device: DeviceId, generation: u64) -> bool {
        let Ok(_command) = self.capture_edits.lock() else {
            return false;
        };
        if !self.admission.capture_allowed()
            || self.global.blocked()
            || self.trust.check(device, generation).is_err()
        {
            return false;
        }
        let service = self.profile.policy();
        let Ok(snapshot) = service.snapshot() else {
            return false;
        };
        if snapshot.epochs.deletion != self.lifecycle.deletion_epoch()
            || !self.scope(memory_resource(), Stage::Persist, &snapshot.epochs)
        {
            return false;
        }
        let resource = phone_microphone(device);
        let existing_memory = self.scope(resource.clone(), Stage::Persist, &snapshot.epochs);
        let mut grants = snapshot.grants;
        for prior in &mut grants {
            if prior.permission == Permission::Perception && prior.use_scope == UseScope::LongTerm {
                prior.resources.remove(&resource);
            }
        }
        grants.retain(|g| !g.resources.is_empty());
        let mk_grant = |permission, expires_at| Grant {
            id: GrantId::new(),
            permission,
            resources: BTreeSet::from([resource.clone()]),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at,
            revoked: false,
        };
        grants.push(mk_grant(Permission::Perception, None));
        if !existing_memory {
            grants.push(mk_grant(Permission::Memory, None));
        }
        crate::agent_background::extend(&mut grants, &resource);
        if self.trust.check(device, generation).is_err() || !self.admission.capture_allowed() {
            return false;
        }
        if service
            .replace_grants(
                snapshot.epochs.policy,
                grants,
                "auto-persistent-phone-capture",
            )
            .is_err()
        {
            return false;
        }
        let key = device.to_string();
        if let Ok(mut paused) = self.paused_devices.lock() {
            paused.remove(&key);
        }
        if let Ok(mut leases) = self.leases.lock()
            && self.admission.capture_allowed()
            && self.trust.check(device, generation).is_ok()
        {
            leases.insert(
                key,
                CaptureLease {
                    generation,
                    until: chrono::Utc::now() + chrono::Duration::days(PERSISTENT_LEASE_DAYS),
                    persistent: true,
                },
            );
            return true;
        }
        false
    }

    pub(super) fn revoke_persistent_perception_grant(&self, device: DeviceId) {
        let resource = phone_microphone(device);
        let service = self.profile.policy();
        let Ok(snapshot) = service.snapshot() else {
            return;
        };
        if !Self::has_persistent_perception_grant(&snapshot.grants, device) {
            return;
        }
        let mut grants = snapshot.grants;
        let mut changed = false;
        for prior in &mut grants {
            if prior.permission == Permission::Perception
                && prior.use_scope == UseScope::LongTerm
                && prior.expires_at.is_none()
                && prior.resources.remove(&resource)
            {
                changed = true;
            }
        }
        grants.retain(|g| !g.resources.is_empty());
        if changed {
            let _ = service.replace_grants(
                snapshot.epochs.policy,
                grants,
                "pause-persistent-phone-capture",
            );
        }
    }

    pub(super) fn active_until(
        &self,
        device: DeviceId,
        generation: u64,
        epochs: &Epochs,
    ) -> Option<TimeMark> {
        if !self.admission.capture_allowed() {
            return None;
        }
        let now = chrono::Utc::now();
        let lease = self.leases.lock().ok()?.get(&device.to_string())?.clone();
        if lease.generation != generation
            || lease.until <= now
            || !self.scope(phone_microphone(device), Stage::Capture, epochs)
            || !self.scope(memory_resource(), Stage::Persist, epochs)
        {
            return None;
        }
        Some(TimeMark {
            utc: lease.until,
            original_timezone: "UTC".into(),
            uncertainty_ms: 0,
        })
    }

    fn allows_source(&self, source: &SourceRef, stage: Stage) -> bool {
        if !self.admission.processing_allowed() || !self.lifecycle.allows_source(source) {
            return false;
        }
        let Ok(stamp) = self.profile.policy().cache_stamp() else {
            return false;
        };
        stamp.epochs.deletion == self.lifecycle.deletion_epoch()
            && self.scope(phone_microphone(source.device_id), stage, &stamp.epochs)
            && self.scope(memory_resource(), stage, &stamp.epochs)
            && self.profile.policy().cache_is_current(&stamp)
    }

    fn has_capture_authority(&self, manifest: &SourceManifest) -> bool {
        let is_pre_pairing_standalone = manifest.control.version == 1
            && manifest.control.epochs.policy == 1
            && manifest.control.epochs.deletion == 1;
        manifest.use_scope == UseScope::LongTerm
            && self
                .trust
                .current(manifest.source.device_id)
                .is_ok_and(|trust| {
                    self.ledger.authorizes_capture(
                        trust.device_id,
                        trust.generation,
                        &manifest.control,
                    ) || (is_pre_pairing_standalone
                        && (self
                            .ledger
                            .has_confirmed_capture(trust.device_id, trust.generation)
                            || self.leases.lock().ok().is_some_and(|leases| {
                                leases.get(&trust.device_id.to_string()).is_some_and(|lease| {
                                    lease.generation == trust.generation
                                        && lease.until > chrono::Utc::now()
                                })
                            })))
                })
    }

    pub(super) fn permits_manifest(&self, manifest: &SourceManifest) -> bool {
        self.has_capture_authority(manifest)
            && self.lifecycle.allows_binary(&manifest.source)
            && self.allows_source(&manifest.source, Stage::Persist)
            && self.allows_source(&manifest.source, Stage::Parse)
    }

    pub(super) fn permits_receipt(&self, manifest: &SourceManifest) -> bool {
        self.has_capture_authority(manifest)
            && self.allows_source(&manifest.source, Stage::QueryDisplay)
    }

    pub(super) fn bind_ingest(
        self: &Arc<Self>,
        manifest: &SourceManifest,
        record: &SourceRecord,
        transport: TransferPermit,
        commit: &mut dyn FnMut() -> Result<(), TransferError>,
    ) -> Result<(), TransferError> {
        let state = self.clone();
        let manifest = manifest.clone();
        let permit: TransferPermit =
            Arc::new(move || transport() && state.permits_manifest(&manifest));
        self.admission
            .with_record(record, permit.clone(), || {
                let stamp = self
                    .profile
                    .policy()
                    .cache_stamp()
                    .map_err(|_| unavailable())?;
                let anchor_ms = record
                    .time
                    .captured_at
                    .utc
                    .min(record.time.received_at.utc)
                    .timestamp_millis();
                self.profile
                    .retention()
                    .register_batch(
                        vec![
                            RetentionRegistration {
                                key: text_retention_key(&record.source),
                                owner: "ING".into(),
                                class: RetentionClass::WorkText,
                                anchor_ms,
                                explicit_until_ms: None,
                                sources: vec![record.source.clone()],
                                derived_keys: vec![],
                            },
                            RetentionRegistration {
                                key: binary_retention_key(&record.source),
                                owner: "ING".into(),
                                class: RetentionClass::OriginalAudio,
                                anchor_ms,
                                explicit_until_ms: None,
                                sources: vec![record.source.clone()],
                                derived_keys: vec![],
                            },
                        ],
                        stamp.epochs,
                    )
                    .map_err(|_| unavailable())?;
                if !permit() {
                    return Err(unavailable());
                }
                Ok(commit())
            })
            .map_err(|_| TransferError::Denied)?
    }

    pub(super) fn grant_capture(
        &self,
        device: DeviceId,
        generation: u64,
        policy: u64,
        minutes: u32,
        persistent_flag: bool,
    ) -> Result<(), UiError> {
        let _command = self.capture_edits.lock().map_err(|_| unavailable())?;
        let is_persistent = persistent_flag || minutes == 0;
        if (!is_persistent && !(1..=1440).contains(&minutes)) || !self.admission.capture_allowed() {
            return Err(error(
                "phone_capture_paused",
                "手机采集授权需要可用的采集状态与有效期限。",
            ));
        }
        self.trust.check(device, generation).map_err(trust_error)?;
        let service = self.profile.policy();
        let snapshot = service.snapshot().map_err(|_| unavailable())?;
        if snapshot.epochs.policy != policy
            || snapshot.epochs.deletion != self.lifecycle.deletion_epoch()
        {
            return Err(error(
                "phone_policy_changed",
                "当前授权已变化，请刷新设备设置。",
            ));
        }
        if !self.scope(memory_resource(), Stage::Persist, &snapshot.epochs) {
            return Err(error(
                "phone_memory_required",
                "开启工作记忆后，可授权手机采集并保存音频。",
            ));
        }
        let until = if is_persistent {
            chrono::Utc::now() + chrono::Duration::days(PERSISTENT_LEASE_DAYS)
        } else {
            chrono::Utc::now() + chrono::Duration::minutes(i64::from(minutes))
        };
        let resource = phone_microphone(device);
        let existing_memory = self.scope(resource.clone(), Stage::Persist, &snapshot.epochs);
        let mut grants = snapshot.grants;
        for prior in &mut grants {
            if prior.permission == Permission::Perception && prior.use_scope == UseScope::LongTerm {
                prior.resources.remove(&resource);
            }
        }
        grants.retain(|g| !g.resources.is_empty());
        let grant = |permission, expires_at| Grant {
            id: GrantId::new(),
            permission,
            resources: BTreeSet::from([resource.clone()]),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at,
            revoked: false,
        };
        grants.push(grant(
            Permission::Perception,
            if is_persistent { None } else { Some(until) },
        ));
        if !existing_memory {
            grants.push(grant(Permission::Memory, None));
        }
        crate::agent_background::extend(&mut grants, &resource);
        self.trust.check(device, generation).map_err(trust_error)?;
        if !self.admission.capture_allowed() {
            return Err(error(
                "phone_capture_paused",
                "采集已暂停，请核对控制状态。",
            ));
        }
        service
            .replace_grants(
                policy,
                grants,
                if is_persistent {
                    "explicit-persistent-phone-capture"
                } else {
                    "explicit-phone-capture"
                },
            )
            .map_err(|_| unavailable())?;
        let key = device.to_string();
        if let Ok(mut paused) = self.paused_devices.lock() {
            paused.remove(&key);
        }
        let mut leases = self.leases.lock().map_err(|_| unavailable())?;
        if self.admission.capture_allowed() && self.trust.check(device, generation).is_ok() {
            leases.insert(
                key,
                CaptureLease {
                    generation,
                    until,
                    persistent: is_persistent,
                },
            );
            Ok(())
        } else {
            Err(error(
                "phone_capture_paused",
                "采集或设备授权已变化，请重新核对。",
            ))
        }
    }
}
