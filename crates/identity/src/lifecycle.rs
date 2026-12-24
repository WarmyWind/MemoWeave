//! Independent sample-original deletion and feature revocation. No re-extraction.
use crate::{enrollment::*, *};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_storage::{BlobReceipt, CommandSpec, CompareAndSwap, Migration, StorageError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::Arc};
#[path = "voice_text_expiry.rs"]
mod text_expiry;

pub fn migration() -> Migration {
    Migration {
        owner: "IDN",
        version: 3,
        tables: &[
            "idn_voice_profile_denials",
            "idn_voice_source_denials",
            "idn_voice_operations",
            "idn_voice_pending_blobs",
        ],
        sql: include_str!("../migrations/003_voice_lifecycle.sql"),
    }
}
pub fn reassessment_migration() -> Migration {
    Migration {
        owner: "IDN",
        version: 4,
        tables: &["idn_lifecycle_operations"],
        sql: "CREATE TABLE idn_lifecycle_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,complete INTEGER NOT NULL,identity_checked INTEGER NOT NULL,identity_usable INTEGER NOT NULL,profiles_checked INTEGER NOT NULL,profiles_usable INTEGER NOT NULL);",
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VoiceControlAction {
    DeleteSampleOriginal { sample_id: EntityId },
    RevokeProfileFeatures { profile_id: EntityId },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VoiceControlIntent {
    pub operation: RunId,
    pub expected_profile: RevisionRef,
    pub action: VoiceControlAction,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VoiceControlCommand {
    pub intent: VoiceControlIntent,
    pub confirmation: EvidenceRef,
}
pub fn voice_control_text(intent: &VoiceControlIntent) -> String {
    serde_json::to_string(intent).expect("data-only voice control")
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VoiceCleanupReceipt {
    pub operation: RunId,
    pub profile_revisions: Vec<RevisionRef>,
    pub removed_features: u64,
    pub removed_originals: u64,
    pub pending_blob_removals: u64,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct VoiceControlContract {
    pub command: VoiceControlCommand,
    pub receipt: VoiceCleanupReceipt,
}
pub type VoiceControlGate = Arc<dyn Fn(&VoiceControlCommand) -> bool + Send + Sync>;
pub type VoiceLifecycleGate = Arc<dyn Fn(&ports::LifecycleCommand) -> bool + Send + Sync>;
/// A Root-bound real acoustic result, not a serialized model authority token.
pub struct CurrentMatchRequest<'a> {
    pub segment: &'a SpeakerSegment,
    pub feature: &'a VoiceFeature,
    pub profile_ids: &'a [EntityId],
    pub scope: &'a memoweave_policy::UseScope,
    pub domain: &'a str,
    pub policy: &'a MatchingPolicy,
}
pub(crate) fn failed(_: impl std::fmt::Display) -> IdentityError {
    IdentityError::Pending
}

impl EnrollmentStore {
    /// Operational callers load current authorized profiles here rather than
    /// reusing a previously cloned biometric profile after revocation. Root
    /// still binds the actual MDL result and checks the job at identity commit.
    pub fn match_current(
        &self,
        request: CurrentMatchRequest<'_>,
        live: &dyn Fn() -> bool,
    ) -> Result<AcousticDecision, IdentityError> {
        if request.profile_ids.len() > 64
            || request
                .profile_ids
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != request.profile_ids.len()
        {
            return Err(IdentityError::Invalid);
        }
        let source_live = || {
            live()
                && self
                    .sources
                    .current(&request.segment.evidence.source, request.scope)
                    .is_ok_and(|s| {
                        s.revision == request.segment.evidence.source_revision
                            && s.availability.raw == Availability::Available
                    })
        };
        if !source_live() {
            return Err(IdentityError::Revoked);
        }
        let profiles = request
            .profile_ids
            .iter()
            .map(|id| self.profile(*id))
            .collect::<Result<Vec<_>, _>>()?;
        if !source_live() {
            return Err(IdentityError::Revoked);
        }
        let decision = match_open_set(
            request.segment.cluster,
            &request.segment.quality,
            request.feature,
            &profiles,
            request.domain,
            request.policy,
        )?;
        if !source_live() {
            return Err(IdentityError::Revoked);
        }
        for previous in &profiles {
            if self.profile(previous.profile_id)?.revision != previous.revision {
                return Err(IdentityError::Revoked);
            }
        }
        if !source_live() {
            return Err(IdentityError::Revoked);
        }
        Ok(decision)
    }
    pub fn voice_dependencies(
        &self,
        command: &ports::LifecycleCommand,
    ) -> Result<Vec<ports::LifecycleDependency>, IdentityError> {
        if !(self.lifecycle_gate)(command)
            || command.targets.len() > 10000
            || command
                .targets
                .iter()
                .any(|s| !command.scope.allowed_sources.contains(s))
        {
            return Err(IdentityError::Revoked);
        }
        let keys = serde_json::to_string(
            &command
                .targets
                .iter()
                .map(SourceRef::idempotency_key)
                .collect::<Vec<_>>(),
        )
        .map_err(failed)?;
        let rows:Vec<String>=self.reader.query(|c|c.query_map("SELECT record_json FROM idn_samples WHERE source_key IN (SELECT value FROM json_each(?1)) OR (json_extract(record_json,'$.consent_witness.source.device_id')||':'||json_extract(record_json,'$.consent_witness.source.stream_id')||':'||json_extract(record_json,'$.consent_witness.source.sequence')) IN (SELECT value FROM json_each(?1))",[&keys],|r|r.get(0))).map_err(failed)?;
        let mut result = std::collections::BTreeMap::new();
        for raw in rows {
            let sample: EnrollmentSample = serde_json::from_str(&raw).map_err(failed)?;
            let profile = self.current_unchecked(sample.profile_id)?;
            let entry =
                result
                    .entry(sample.profile_id)
                    .or_insert_with(|| ports::LifecycleDependency {
                        object_id: sample.profile_id,
                        revision: profile.map(|p| p.revision),
                        sources: vec![],
                        canonical_groups: vec![],
                    });
            for source in [sample.evidence.source, sample.consent_witness.source] {
                if !entry.sources.contains(&source) {
                    entry.sources.push(source)
                }
            }
        }
        Ok(result.into_values().collect())
    }
    pub(crate) fn voice_enrollment_allowed(&self, command: &EnrollmentCommand) -> bool {
        self.reader.query(|c|c.query_row("SELECT (EXISTS(SELECT 1 FROM idn_voice_source_denials WHERE source_key IN (?1,?4)) OR (NOT ?3 AND EXISTS(SELECT 1 FROM idn_voice_profile_denials WHERE profile_id=?2)))",(command.segment.evidence.source.idempotency_key(),command.profile_id.to_string(),command.consent.action=="reenroll_voice",command.consent_witness.source.idempotency_key()),|r|r.get::<_,bool>(0))).is_ok_and(|denied|!denied)
    }

    fn voice_profile_after_cleanup(
        &self,
        id: EntityId,
        removed: &BTreeSet<EntityId>,
        rebuild_features: bool,
    ) -> Result<Option<VoiceProfileVersion>, IdentityError> {
        let Some(mut profile) = self.current_unchecked(id)? else {
            return Ok(None);
        };
        if rebuild_features {
            let remaining = self.reader.query(|db| db.query_map(
                "SELECT record_json FROM idn_samples WHERE profile_id=?1 ORDER BY sample_id",
                [id.to_string()], |r| r.get::<_, String>(0),
            )).map_err(failed)?;
            profile.features.clear();
            profile.enrollment_sample_ids.clear();
            for raw in remaining {
                let sample: EnrollmentSample = serde_json::from_str(&raw).map_err(failed)?;
                if !removed.contains(&sample.sample_id) && let Some(feature) = sample.feature {
                    feature.validate()?;
                    if feature.space != profile.space {
                        return Err(IdentityError::IncompatibleSpace);
                    }
                    profile.features.push(feature);
                    profile.enrollment_sample_ids.push(sample.sample_id);
                }
            }
            profile.enabled = !profile.features.is_empty();
        }
        let number = profile.revision.number.checked_add(1)
            .filter(|n| *n <= MAX_WIRE_INTEGER).ok_or(IdentityError::Invalid)?;
        profile.revision = RevisionRef { entity_id: id, revision_id: RevisionId::new(), number };
        profile.validate()?;
        Ok(Some(profile))
    }

    /// Root invokes this before/alongside ING cleanup using the same operation
    /// and current deletion gate. Remaining features are reused, never inferred.
    pub fn cleanup_voice_sources(
        &self,
        command: &ports::LifecycleCommand,
    ) -> Result<VoiceCleanupReceipt, IdentityError> {
        let _lock = self.writes.lock().map_err(failed)?;
        if !(self.lifecycle_gate)(command)
            || !matches!(
                command.action,
                ports::LifecycleAction::Delete | ports::LifecycleAction::Exclude
            )
            || command.targets.len() > 10000
            || command
                .targets
                .iter()
                .any(|s| !command.scope.allowed_sources.contains(s) || s.validate().is_err())
        {
            return Err(IdentityError::Revoked);
        }
        let hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(command).map_err(failed)?)
        );
        if let Some(mut receipt) = self.voice_operation(command.operation_id, &hash)? {
            receipt.pending_blob_removals = self.drain_voice_blobs(&command.scope.epochs)?;
            return Ok(receipt);
        }
        let all = command.artifacts == ports::LifecycleArtifacts::AllArtifacts;
        let keys = command
            .targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<Vec<_>>();
        let keys_json = serde_json::to_string(&keys).map_err(failed)?;
        let rows:Vec<(String,Option<String>)>=self.reader.query(|c|c.query_map("SELECT record_json,blob_json FROM idn_samples WHERE source_key IN (SELECT value FROM json_each(?1)) OR (?2 AND (json_extract(record_json,'$.consent_witness.source.device_id')||':'||json_extract(record_json,'$.consent_witness.source.stream_id')||':'||json_extract(record_json,'$.consent_witness.source.sequence')) IN (SELECT value FROM json_each(?1)))",(&keys_json,all),|r|Ok((r.get(0)?,r.get(1)?)))).map_err(failed)?;
        let mut samples = vec![];
        let mut blobs = vec![];
        for (raw, blob) in rows {
            let mut sample: EnrollmentSample = serde_json::from_str(&raw).map_err(failed)?;
            if let Some(raw) = blob {
                blobs.push(serde_json::from_str::<BlobReceipt>(&raw).map_err(failed)?)
            };
            sample.original_retained = false;
            samples.push(sample)
        }
        let selected = samples
            .iter()
            .map(|s| s.sample_id)
            .collect::<std::collections::BTreeSet<_>>();
        let mut profiles = vec![];
        let mut cas = vec![];
        for id in samples
            .iter()
            .map(|s| s.profile_id)
            .collect::<std::collections::BTreeSet<_>>()
        {
            let Some(profile) = self.voice_profile_after_cleanup(id, &selected, all)? else {
                continue;
            };
            cas.push(CompareAndSwap {
                entity_key: format!("profile:{id}"),
                expected_revision: profile.revision.number - 1,
            });
            profiles.push(profile)
        }
        let mut receipt = VoiceCleanupReceipt {
            operation: command.operation_id,
            profile_revisions: profiles.iter().map(|p| p.revision.clone()).collect(),
            removed_features: if all {
                samples.iter().filter(|s| s.feature.is_some()).count() as u64
            } else {
                0
            },
            removed_originals: blobs.len() as u64,
            pending_blob_removals: blobs.len() as u64,
        };
        let spec = CommandSpec {
            idempotency_key: format!("idn:voice-source-cleanup:{}", command.operation_id),
            input_hash: hash.clone(),
            epochs: command.scope.epochs.clone(),
            compare_and_swap: cas,
        };
        self.writer.command(&spec,||if (self.lifecycle_gate)(command){Ok(())}else{Err(StorageError::Rejected("voice-lifecycle-revoked".into()))},|tx|{
            for key in &keys {tx.execute("INSERT INTO idn_voice_source_denials VALUES(?1,?2) ON CONFLICT(source_key) DO UPDATE SET all_artifacts=MAX(all_artifacts,excluded.all_artifacts)",(key,all))?;}
            for sample in &samples {
                if all {tx.execute("DELETE FROM idn_samples WHERE sample_id=?1",[sample.sample_id.to_string()])?;}
                else {tx.execute("UPDATE idn_samples SET record_json=?2,blob_json=NULL WHERE sample_id=?1",(sample.sample_id.to_string(),serde_json::to_string(sample).map_err(|_|StorageError::Rejected("voice-sample".into()))?))?;}
            }
            for profile in &profiles {
                if all{tx.execute("DELETE FROM idn_profile_history WHERE profile_id=?1",[profile.profile_id.to_string()])?;}
                let raw=serde_json::to_string(profile).map_err(|_|StorageError::Rejected("voice-profile".into()))?;
                tx.execute("UPDATE idn_profiles SET current_json=?2 WHERE profile_id=?1",(profile.profile_id.to_string(),&raw))?;
                tx.execute("INSERT INTO idn_profile_history VALUES(?1,?2,?3)",(profile.profile_id.to_string(),profile.revision.number as i64,&raw))?;
            }
            for blob in &blobs {tx.execute("INSERT OR IGNORE INTO idn_voice_pending_blobs VALUES(?1,?2)",(&blob.encrypted_sha256,serde_json::to_string(blob).map_err(|_|StorageError::Rejected("voice-blob".into()))?))?;}
            tx.execute("INSERT INTO idn_voice_operations VALUES(?1,?2,?3)",(command.operation_id.to_string(),&hash,serde_json::to_string(&receipt).map_err(|_|StorageError::Rejected("voice-receipt".into()))?))?;
            tx.emit("voice_profile.sources_removed",serde_json::json!({"operation":command.operation_id,"profiles":receipt.profile_revisions,"all_artifacts":all}))?;
            serde_json::to_value(&receipt).map_err(|_|StorageError::Rejected("voice-receipt".into()))
        }).map_err(failed)?;
        receipt.pending_blob_removals = self.drain_voice_blobs(&command.scope.epochs)?;
        Ok(receipt)
    }
    pub fn with_voice_control_gate(mut self, gate: VoiceControlGate) -> Self {
        self.control_gate = gate;
        self
    }
    pub fn with_voice_lifecycle_gate(mut self, gate: VoiceLifecycleGate) -> Self {
        self.lifecycle_gate = gate;
        self
    }
    pub(crate) fn voice_lifecycle_allows(
        &self,
        sample: &EnrollmentSample,
        access: VoiceAccess,
    ) -> Result<bool, IdentityError> {
        let source: Vec<i64> = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT all_artifacts FROM idn_voice_source_denials WHERE source_key=?1",
                    [sample.evidence.source.idempotency_key()],
                    |r| r.get(0),
                )
            })
            .map_err(failed)?;
        if source
            .first()
            .is_some_and(|all| *all != 0 || matches!(access, VoiceAccess::SampleAudio))
        {
            return Ok(false);
        }
        if matches!(access, VoiceAccess::Feature) {
            let profile: Vec<String> = self
                .reader
                .query(|c| {
                    c.query_map(
                        "SELECT profile_id FROM idn_voice_profile_denials WHERE profile_id=?1",
                        [sample.profile_id.to_string()],
                        |r| r.get(0),
                    )
                })
                .map_err(failed)?;
            return Ok(profile.is_empty() && sample.feature.is_some());
        }
        Ok(true)
    }
    pub fn control_voice(
        &self,
        command: &VoiceControlCommand,
    ) -> Result<VoiceCleanupReceipt, IdentityError> {
        let _lock = self.writes.lock().map_err(failed)?;
        let intent = &command.intent;
        let proof = format!("{:x}", Sha256::digest(voice_control_text(intent)));
        let live =
            || (self.control_gate)(command) && self.consent_current(&command.confirmation, &proof);
        if !live() || intent.epochs.validate().is_err() {
            return Err(IdentityError::Revoked);
        }
        let hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(command).map_err(failed)?)
        );
        if let Some(mut receipt) = self.voice_operation(intent.operation, &hash)? {
            receipt.pending_blob_removals = self.drain_voice_blobs(&intent.epochs)?;
            return Ok(receipt);
        }
        let mut profile = self
            .current_unchecked(intent.expected_profile.entity_id)?
            .ok_or(IdentityError::Invalid)?;
        if profile.revision != intent.expected_profile {
            return Err(IdentityError::Invalid);
        }
        let rows: Vec<(String, Option<String>)> = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT record_json,blob_json FROM idn_samples WHERE profile_id=?1",
                    [profile.profile_id.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .map_err(failed)?;
        let mut changed = vec![];
        let mut blobs = vec![];
        let mut removed_features = 0;
        let revoke = matches!(
            intent.action,
            VoiceControlAction::RevokeProfileFeatures { .. }
        );
        match intent.action {
            VoiceControlAction::RevokeProfileFeatures { profile_id }
                if profile_id != profile.profile_id =>
            {
                return Err(IdentityError::Invalid);
            }
            VoiceControlAction::DeleteSampleOriginal { sample_id }
                if !rows.iter().any(|(s, _)| {
                    serde_json::from_str::<EnrollmentSample>(s)
                        .is_ok_and(|s| s.sample_id == sample_id)
                }) =>
            {
                return Err(IdentityError::Invalid);
            }
            _ => (),
        }
        for (raw, blob) in rows {
            let mut sample: EnrollmentSample = serde_json::from_str(&raw).map_err(failed)?;
            if revoke {
                removed_features += u64::from(sample.feature.take().is_some());
                changed.push(sample)
            } else if matches!(intent.action,VoiceControlAction::DeleteSampleOriginal{sample_id} if sample_id==sample.sample_id)
            {
                sample.original_retained = false;
                if let Some(blob) = blob {
                    blobs.push(serde_json::from_str::<BlobReceipt>(&blob).map_err(failed)?)
                }
                changed.push(sample)
            }
        }
        let number = profile
            .revision
            .number
            .checked_add(1)
            .filter(|n| *n <= MAX_WIRE_INTEGER)
            .ok_or(IdentityError::Invalid)?;
        profile.revision = RevisionRef {
            entity_id: profile.profile_id,
            revision_id: RevisionId::new(),
            number,
        };
        if revoke {
            profile.enabled = false;
            profile.features.clear();
            profile.enrollment_sample_ids.clear()
        }
        let mut receipt = VoiceCleanupReceipt {
            operation: intent.operation,
            profile_revisions: vec![profile.revision.clone()],
            removed_features,
            removed_originals: blobs.len() as u64,
            pending_blob_removals: blobs.len() as u64,
        };
        let spec = CommandSpec {
            idempotency_key: format!("idn:voice-control:{}", intent.operation),
            input_hash: hash.clone(),
            epochs: intent.epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("profile:{}", profile.profile_id),
                expected_revision: intent.expected_profile.number,
            }],
        };
        self.writer.command(&spec,||if live(){Ok(())}else{Err(StorageError::Rejected("voice-control-revoked".into()))},|tx|{
            for sample in &changed {
                tx.execute(if revoke{"UPDATE idn_samples SET record_json=?2,sample_key=CASE WHEN instr(sample_key,':erased:')=0 THEN sample_key||':erased:'||sample_id ELSE sample_key END WHERE sample_id=?1"}else{"UPDATE idn_samples SET record_json=?2,blob_json=NULL WHERE sample_id=?1"},(sample.sample_id.to_string(),serde_json::to_string(sample).map_err(|_|StorageError::Rejected("voice-sample".into()))?))?;
                if revoke {tx.execute("INSERT INTO idn_voice_source_denials VALUES(?1,1) ON CONFLICT(source_key) DO UPDATE SET all_artifacts=1",[sample.consent_witness.source.idempotency_key()])?;}
            }
            if revoke {
                tx.execute("INSERT OR IGNORE INTO idn_voice_profile_denials VALUES(?1)",[profile.profile_id.to_string()])?;
                tx.execute("DELETE FROM idn_profile_history WHERE profile_id=?1",[profile.profile_id.to_string()])?;
            }
            let raw=serde_json::to_string(&profile).map_err(|_|StorageError::Rejected("voice-profile".into()))?;
            tx.execute("UPDATE idn_profiles SET current_json=?2 WHERE profile_id=?1",(profile.profile_id.to_string(),&raw))?;
            tx.execute("INSERT INTO idn_profile_history VALUES(?1,?2,?3)",(profile.profile_id.to_string(),number as i64,&raw))?;
            for blob in &blobs {tx.execute("INSERT OR IGNORE INTO idn_voice_pending_blobs VALUES(?1,?2)",(&blob.encrypted_sha256,serde_json::to_string(blob).map_err(|_|StorageError::Rejected("voice-blob".into()))?))?;}
            tx.execute("INSERT INTO idn_voice_operations VALUES(?1,?2,?3)",(intent.operation.to_string(),&hash,serde_json::to_string(&receipt).map_err(|_|StorageError::Rejected("voice-receipt".into()))?))?;
            tx.emit("voice_profile.controlled",serde_json::json!({"revision":profile.revision,"feature_revoked":revoke}))?;
            serde_json::to_value(&receipt).map_err(|_|StorageError::Rejected("voice-receipt".into()))
        }).map_err(failed)?;
        receipt.pending_blob_removals = self.drain_voice_blobs(&intent.epochs)?;
        Ok(receipt)
    }
    fn voice_operation(
        &self,
        operation: RunId,
        hash: &str,
    ) -> Result<Option<VoiceCleanupReceipt>, IdentityError> {
        let rows:Vec<(String,String)>=self.reader.query(|c|c.query_map("SELECT input_hash,receipt_json FROM idn_voice_operations WHERE operation_id=?1",[operation.to_string()],|r|Ok((r.get(0)?,r.get(1)?)))).map_err(failed)?;
        if let Some((old, raw)) = rows.first() {
            if old != hash {
                return Err(IdentityError::Invalid);
            };
            Ok(Some(serde_json::from_str(raw).map_err(failed)?))
        } else {
            Ok(None)
        }
    }
    /// Retry only already-committed deletion work, including after a crash.
    /// No inference, raw-source read, or new matching/enrollment is performed.
    pub fn recover_voice_cleanup(&self, epochs: &Epochs) -> Result<u64, IdentityError> {
        let _lock = self.writes.lock().map_err(failed)?;
        self.drain_voice_blobs(epochs)
    }
    fn drain_voice_blobs(&self, epochs: &Epochs) -> Result<u64, IdentityError> {
        let rows: Vec<(String, String)> = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT sha256,blob_json FROM idn_voice_pending_blobs LIMIT 10000",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .map_err(failed)?;
        for (sha, raw) in rows {
            let blob: BlobReceipt = serde_json::from_str(&raw).map_err(failed)?;
            if self.blobs.remove(&blob).is_err() {
                continue;
            }
            let spec = CommandSpec {
                idempotency_key: format!("idn:voice-blob-removed:{sha}"),
                input_hash: format!("{:x}", Sha256::digest(&raw)),
                epochs: epochs.clone(),
                compare_and_swap: vec![],
            };
            self.writer
                .command(
                    &spec,
                    || Ok(()),
                    |tx| {
                        tx.execute(
                            "DELETE FROM idn_voice_pending_blobs WHERE sha256=?1",
                            [&sha],
                        )?;
                        Ok(serde_json::json!({"removed":true}))
                    },
                )
                .map_err(failed)?;
        }
        self.reader
            .query(|c| {
                c.query_row("SELECT count(*) FROM idn_voice_pending_blobs", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .map(|count| count as u64)
            .map_err(failed)
    }
}

/// A single IDN participant composes attribution and enrollment without exposing
/// either private table set to LIF or the Root.
pub struct IdentityLifecyclePort {
    pub identities: Arc<crate::revisions::IdentityStore>,
    pub enrollment: Arc<EnrollmentStore>,
    pub gate: VoiceLifecycleGate,
}
type ProofChecks = (
    Vec<(RevisionRef, bool)>,
    Vec<(EntityId, Option<RevisionRef>, bool)>,
);
impl IdentityLifecyclePort {
    fn reassessment(&self, c: &ports::LifecycleCommand) -> Result<ProofChecks, DomainError> {
        self.check(c)?;
        let identities = self
            .identities
            .reassess_identities(c)
            .map_err(|_| self.error(c, ErrorCode::SourceUnavailable))?;
        let dependencies = self
            .enrollment
            .voice_dependencies(c)
            .map_err(|_| self.error(c, ErrorCode::SourceUnavailable))?;
        let mut profiles = vec![];
        for d in dependencies {
            let before = self
                .enrollment
                .current_unchecked(d.object_id)
                .map_err(|_| self.error(c, ErrorCode::SourceUnavailable))?;
            let usable = match self.enrollment.profile(d.object_id) {
                Ok(_) => true,
                Err(
                    IdentityError::Revoked
                    | IdentityError::Invalid
                    | IdentityError::Rejected(_)
                    | IdentityError::IncompatibleSpace,
                ) => false,
                Err(_) => return Err(self.error(c, ErrorCode::SourceUnavailable)),
            };
            let revision = before.as_ref().map(|p| p.revision.clone());
            if self
                .enrollment
                .current_unchecked(d.object_id)
                .map_err(|_| self.error(c, ErrorCode::SourceUnavailable))?
                .as_ref()
                .map(|p| p.revision.clone())
                != revision
            {
                return Err(self.error(c, ErrorCode::Conflict));
            }
            profiles.push((d.object_id, revision, usable));
        }
        profiles.sort_by_key(|p| p.0);
        self.check(c)?;
        Ok((identities, profiles))
    }
    fn bind_operation(&self, c: &ports::LifecycleCommand) -> Result<bool, DomainError> {
        let hash = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(c).map_err(|_| self.error(c, ErrorCode::InvalidInput))?
            )
        );
        self.enrollment
            .writer
            .command(
                &CommandSpec {
                    idempotency_key: format!("idn:port-bind:{}", c.operation_id),
                    input_hash: hash.clone(),
                    epochs: c.scope.epochs.clone(),
                    compare_and_swap: vec![],
                },
                || {
                    self.check(c)
                        .map_err(|_| StorageError::Rejected("idn-lifecycle-authority".into()))
                },
                |tx| {
                    let prior = tx.query_map(
                        "SELECT input_hash FROM idn_lifecycle_operations WHERE operation_id=?1",
                        [c.operation_id.to_string()],
                        |r| r.get::<_, String>(0),
                    )?;
                    if prior.first().is_some_and(|p| p != &hash) {
                        return Err(StorageError::Conflict);
                    }
                    tx.execute(
                        "INSERT OR IGNORE INTO idn_lifecycle_operations VALUES(?1,?2,0,0,0,0,0)",
                        [c.operation_id.to_string(), hash.clone()],
                    )?;
                    Ok(serde_json::json!(true))
                },
            )
            .map_err(|_| self.error(c, ErrorCode::Conflict))?;
        self.enrollment
            .reader
            .query(|db| {
                db.query_row(
                    "SELECT complete FROM idn_lifecycle_operations WHERE operation_id=?1",
                    [c.operation_id.to_string()],
                    |r| r.get(0),
                )
            })
            .map_err(|_| self.error(c, ErrorCode::SourceUnavailable))
    }
    fn complete_operation(
        &self,
        c: &ports::LifecycleCommand,
        remaining: u64,
        checks: Option<&ProofChecks>,
    ) -> Result<(), DomainError> {
        if remaining > 0 {
            return Ok(());
        }
        let hash = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(c).map_err(|_| self.error(c, ErrorCode::InvalidInput))?
            )
        );
        let counts = checks
            .map(|(i, p)| {
                (
                    i.len(),
                    i.iter().filter(|(_, v)| *v).count(),
                    p.len(),
                    p.iter().filter(|(_, _, v)| *v).count(),
                )
            })
            .unwrap_or_default();
        let validate = || {
            self.check(c)
                .map_err(|_| StorageError::Rejected("idn-lifecycle-authority".into()))?;
            if let Some(expected) = checks
                && !self
                    .reassessment(c)
                    .as_ref()
                    .is_ok_and(|actual| actual == expected)
            {
                return Err(StorageError::Rejected(
                    "idn-reassessment-proof-changed".into(),
                ));
            }
            Ok(())
        };
        self.enrollment.writer.command(&CommandSpec{idempotency_key:format!("idn:port-complete:{}",c.operation_id),input_hash:hash,epochs:c.scope.epochs.clone(),compare_and_swap:vec![]},validate,|tx|{
            tx.execute("UPDATE idn_lifecycle_operations SET complete=1,identity_checked=?2,identity_usable=?3,profiles_checked=?4,profiles_usable=?5 WHERE operation_id=?1",(c.operation_id.to_string(),counts.0 as i64,counts.1 as i64,counts.2 as i64,counts.3 as i64))?;
            tx.emit("identity.lifecycle.completed",serde_json::json!({"operation":c.operation_id,"identities_checked":counts.0,"identities_usable":counts.1,"profiles_checked":counts.2,"profiles_usable":counts.3}))?;Ok(serde_json::json!(true))
        }).map_err(|_|self.error(c,ErrorCode::Conflict))?;
        Ok(())
    }
    fn ready(&self) -> bool {
        Arc::ptr_eq(self.identities.lifecycle_sources(),&self.enrollment.sources)
            && self.enrollment.reader.query(|db|db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='idn_lifecycle_operations'",[],|r|r.get::<_,i64>(0))).is_ok_and(|n|n==1)
    }
    fn check(&self, command: &ports::LifecycleCommand) -> Result<(), DomainError> {
        if !self.ready()
            || !(self.gate)(command)
            || command.scope.epochs.validate().is_err()
            || command.targets.len() > 10000
            || command.targets.is_empty()
            || command
                .targets
                .iter()
                .any(|s| s.validate().is_err() || !command.scope.allowed_sources.contains(s))
        {
            return Err(self.error(command, ErrorCode::NotAuthorized));
        }
        if matches!(command.action, ports::LifecycleAction::Reindex)
            && command.targets.iter().any(|s| {
                !self
                    .enrollment
                    .sources
                    .lifecycle_identity(s)
                    .is_ok_and(|i| i.use_scope == memoweave_policy::UseScope::LongTerm)
            })
        {
            return Err(self.error(command, ErrorCode::NotAuthorized));
        }
        Ok(())
    }
    fn error(&self, command: &ports::LifecycleCommand, code: ErrorCode) -> DomainError {
        DomainError {
            code,
            message_key: "identity.lifecycle.unavailable".into(),
            retryable: false,
            trace_id: command.operation_id,
            field: None,
        }
    }
}
impl ports::LifecycleParticipant for IdentityLifecyclePort {
    fn module_id(&self) -> &'static str {
        "IDN"
    }
    fn capabilities(&self) -> ports::LifecycleCapabilities {
        let ready = self.ready();
        ports::LifecycleCapabilities {
            contract_version: 2,
            dependencies: ready,
            invalidate: ready,
            cleanup: ready,
            export: ready,
            reassess: ready,
            binary_only: ready,
        }
    }
    fn inspect(
        &self,
        command: &ports::LifecycleCommand,
    ) -> Result<Vec<ports::LifecycleDependency>, DomainError> {
        self.check(command)?;
        let mut result = self
            .identities
            .identity_dependencies(command)
            .map_err(|_| self.error(command, ErrorCode::SourceUnavailable))?;
        result.extend(
            self.enrollment
                .voice_dependencies(command)
                .map_err(|_| self.error(command, ErrorCode::SourceUnavailable))?,
        );
        self.check(command)?;
        Ok(result)
    }
    fn export(
        &self,
        command: &ports::LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<ports::PortablePage, DomainError> {
        self.check(command)?;
        if !matches!(command.action, ports::LifecycleAction::Export)
            || after.is_some()
            || !(1..=128).contains(&limit)
        {
            return Err(self.error(command, ErrorCode::InvalidInput));
        }
        // Voice vectors, enrollment samples and identity feedback are never
        // portable business objects. MEM exports separately authorized facts.
        Ok(ports::PortablePage {
            objects: vec![],
            next: None,
        })
    }
    fn apply(
        &self,
        command: &ports::LifecycleCommand,
    ) -> Result<ports::LifecycleReceipt, DomainError> {
        self.check(command)?;
        if matches!(command.action, ports::LifecycleAction::Export)
            || matches!(command.action, ports::LifecycleAction::Reindex)
                && command.artifacts != ports::LifecycleArtifacts::AllArtifacts
        {
            return Err(self.error(command, ErrorCode::Unsupported));
        }
        if self.bind_operation(command)? {
            return Ok(self.receipt(command, 0));
        }
        let mut checked = None;
        let remaining = match command.action {
            ports::LifecycleAction::Delete | ports::LifecycleAction::Exclude => {
                self.identities
                    .cleanup_identities(command)
                    .map_err(|_| self.error(command, ErrorCode::Conflict))?;
                self.enrollment
                    .cleanup_voice_sources(command)
                    .map_err(|_| self.error(command, ErrorCode::Conflict))?
                    .pending_blob_removals
            }
            ports::LifecycleAction::Reindex => {
                checked = Some(self.reassessment(command)?);
                0
            }
            ports::LifecycleAction::Export => {
                return Err(self.error(command, ErrorCode::Unsupported));
            }
        };
        self.check(command)?;
        self.complete_operation(command, remaining, checked.as_ref())?;
        self.check(command)?;
        Ok(self.receipt(command, remaining))
    }
}
impl IdentityLifecyclePort {
    fn receipt(
        &self,
        command: &ports::LifecycleCommand,
        remaining: u64,
    ) -> ports::LifecycleReceipt {
        ports::LifecycleReceipt {
            module_id: "IDN".into(),
            operation_id: command.operation_id,
            applied_epochs: command.scope.epochs.clone(),
            remaining,
            complete: remaining == 0,
        }
    }
}
