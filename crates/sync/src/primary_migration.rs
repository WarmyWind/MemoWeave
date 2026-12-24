//! Authenticate a source's control checkpoint during migration preparation.
//! The verified result carries no permission to activate a destination.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use memoweave_domain::{DeviceId, EntityId, Epochs, MAX_WIRE_INTEGER, RunId, Validate};
use memoweave_storage::ProfileKey;
use serde::{Deserialize, Serialize};

const DOMAIN: &[u8] = b"MemoWeave/SYN/primary-control-check/v2\0";
const SCHEMA_VERSION: u32 = 2;
const MAX_PROOF_BYTES: usize = 4096;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MigrationCheckError {
    #[error("invalid migration check")]
    Invalid,
    #[error("the source, archive or migration challenge did not match")]
    NotTrusted,
    #[error("the source control checkpoint has an older watermark")]
    Stale,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrimaryPin {
    pub device: DeviceId,
    pub owner: EntityId,
    pub public_key: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationWatermark {
    pub epochs: Epochs,
    pub memory_seq: u64,
}

impl MigrationWatermark {
    fn validate(&self) -> Result<(), MigrationCheckError> {
        if self.epochs.validate().is_err() || self.memory_seq > MAX_WIRE_INTEGER {
            return Err(MigrationCheckError::Invalid);
        }
        Ok(())
    }

    fn covers(&self, older: &Self) -> bool {
        self.epochs.policy >= older.epochs.policy
            && self.epochs.deletion >= older.epochs.deletion
            && self.memory_seq >= older.memory_seq
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationArchive {
    pub backup_id: RunId,
    pub manifest_sha256: String,
    pub watermark: MigrationWatermark,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlCheckRequest {
    schema_version: u32,
    purpose: ControlCheckPurpose,
    source: PrimaryPin,
    destination: DeviceId,
    nonce: RunId,
    archive: MigrationArchive,
    minimum: ControlFloor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected_checkpoint: Option<ControlCheckpoint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlCheckPurpose {
    Preflight,
    DeletionReplay,
    PrimaryRetirement,
}

impl ControlCheckRequest {
    pub fn primary(&self) -> &PrimaryPin {
        &self.source
    }

    pub fn archive(&self) -> &MigrationArchive {
        &self.archive
    }

    pub fn purpose(&self) -> ControlCheckPurpose {
        self.purpose
    }

    pub fn expected_checkpoint(&self) -> Option<&ControlCheckpoint> {
        self.expected_checkpoint.as_ref()
    }

    pub fn operation(&self) -> RunId {
        self.nonce
    }

    pub fn destination(&self) -> DeviceId {
        self.destination
    }

    fn validate(&self) -> Result<(), MigrationCheckError> {
        self.archive.watermark.validate()?;
        self.minimum.watermark.validate()?;
        if self.schema_version != SCHEMA_VERSION
            || self.source.device == self.destination
            || !valid_sha256(&self.archive.manifest_sha256)
            || !(1..=MAX_WIRE_INTEGER).contains(&self.minimum.policy_generation)
            || (self.purpose == ControlCheckPurpose::PrimaryRetirement)
                != self.expected_checkpoint.is_some()
        {
            return Err(MigrationCheckError::Invalid);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlFloor {
    pub watermark: MigrationWatermark,
    pub policy_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlCheckpoint {
    pub watermark: MigrationWatermark,
    pub policy_generation: u64,
    pub policy_sha256: String,
    pub deletion_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_rules_sha256: Option<String>,
}

impl ControlCheckpoint {
    fn validate(&self, request: &ControlCheckRequest) -> Result<(), MigrationCheckError> {
        self.watermark.validate()?;
        if !(1..=MAX_WIRE_INTEGER).contains(&self.policy_generation)
            || !valid_sha256(&self.policy_sha256)
            || !valid_sha256(&self.deletion_sha256)
            || self
                .source_rules_sha256
                .as_ref()
                .is_some_and(|value| !valid_sha256(value))
        {
            return Err(MigrationCheckError::Invalid);
        }
        if !self.watermark.covers(&request.archive.watermark)
            || !self.watermark.covers(&request.minimum.watermark)
            || self.policy_generation < request.minimum.policy_generation
            || request
                .expected_checkpoint
                .as_ref()
                .is_some_and(|expected| expected != self)
        {
            return Err(MigrationCheckError::Stale);
        }
        Ok(())
    }
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ControlAttestation {
    request: ControlCheckRequest,
    checkpoint: ControlCheckpoint,
    signature: String,
}

fn signed_bytes(
    request: &ControlCheckRequest,
    checkpoint: &ControlCheckpoint,
) -> Result<Vec<u8>, MigrationCheckError> {
    let mut message = DOMAIN.to_vec();
    serde_json::to_writer(&mut message, &(request, checkpoint))
        .map_err(|_| MigrationCheckError::Invalid)?;
    Ok(message)
}

pub struct PrimaryControlSigner {
    pin: PrimaryPin,
    signing_key: SigningKey,
}

impl PrimaryControlSigner {
    pub fn from_profile(
        key: &ProfileKey,
        device: DeviceId,
        owner: EntityId,
    ) -> Result<Self, MigrationCheckError> {
        let seed = key
            .derive("memoweave/primary-control-attestation/v1")
            .map_err(|_| MigrationCheckError::Invalid)?;
        let signing_key = SigningKey::from_bytes(&seed);
        let pin = PrimaryPin {
            device,
            owner,
            public_key: signing_key.verifying_key().to_bytes(),
        };
        Ok(Self { pin, signing_key })
    }

    pub fn pin(&self) -> &PrimaryPin {
        &self.pin
    }

    /// The composition root supplies values from an authenticated local archive
    /// and the independently opened source control stores.
    pub fn attest(
        &self,
        request: &ControlCheckRequest,
        archive: &MigrationArchive,
        checkpoint: ControlCheckpoint,
    ) -> Result<Vec<u8>, MigrationCheckError> {
        if request.purpose == ControlCheckPurpose::PrimaryRetirement {
            return Err(MigrationCheckError::Invalid);
        }
        self.sign(request, archive, checkpoint)
    }

    /// Release the retirement receipt only after the composition root stores
    /// the terminal fence. The signed bytes are available to that writer for
    /// recovery of this exact receipt if the publication is interrupted.
    pub fn certify_retirement<E: From<MigrationCheckError>>(
        &self,
        request: &ControlCheckRequest,
        archive: &MigrationArchive,
        checkpoint: ControlCheckpoint,
        persist: impl FnOnce(&[u8]) -> Result<(), E>,
    ) -> Result<Vec<u8>, E> {
        if request.purpose != ControlCheckPurpose::PrimaryRetirement {
            return Err(MigrationCheckError::Invalid.into());
        }
        let proof = self.sign(request, archive, checkpoint)?;
        persist(&proof)?;
        Ok(proof)
    }

    fn sign(
        &self,
        request: &ControlCheckRequest,
        archive: &MigrationArchive,
        checkpoint: ControlCheckpoint,
    ) -> Result<Vec<u8>, MigrationCheckError> {
        request.validate()?;
        if request.source != self.pin || request.archive != *archive {
            return Err(MigrationCheckError::NotTrusted);
        }
        checkpoint.validate(request)?;
        let signature = self.signing_key.sign(&signed_bytes(request, &checkpoint)?);
        serde_json::to_vec(&ControlAttestation {
            request: request.clone(),
            checkpoint,
            signature: URL_SAFE_NO_PAD.encode(signature.to_bytes()),
        })
        .map_err(|_| MigrationCheckError::Invalid)
    }

    pub fn verify_retirement_receipt(
        &self,
        request: &ControlCheckRequest,
        receipt: &[u8],
    ) -> Result<(), MigrationCheckError> {
        if request.source != self.pin || request.purpose != ControlCheckPurpose::PrimaryRetirement {
            return Err(MigrationCheckError::NotTrusted);
        }
        request.validate()?;
        PendingControlCheck(request.clone())
            .verify(receipt)
            .map(|_| ())
    }
}

/// A fresh, destination-owned challenge. Keep the source pin from an independently
/// trusted channel and the minimum from previously trusted control watermarks.
pub struct PendingControlCheck(ControlCheckRequest);

#[derive(Debug)]
pub struct VerifiedControlCheckpoint {
    request: ControlCheckRequest,
    checkpoint: ControlCheckpoint,
}

impl VerifiedControlCheckpoint {
    pub fn checkpoint(&self) -> &ControlCheckpoint {
        &self.checkpoint
    }

    pub fn purpose(&self) -> ControlCheckPurpose {
        self.request.purpose
    }

    /// Bind source retirement to the exact verified checkpoint that the
    /// destination applied. The caller completes isolation before using this.
    pub fn request_retirement(self) -> Result<PendingControlCheck, MigrationCheckError> {
        if self.request.purpose != ControlCheckPurpose::DeletionReplay {
            return Err(MigrationCheckError::Invalid);
        }
        let mut request = self.request;
        request.nonce = RunId::new();
        request.purpose = ControlCheckPurpose::PrimaryRetirement;
        request.expected_checkpoint = Some(self.checkpoint);
        request.validate()?;
        Ok(PendingControlCheck(request))
    }
}

impl PendingControlCheck {
    pub fn recover_deletion_replay(
        saved: ControlCheckRequest,
        destination: DeviceId,
    ) -> Result<Self, MigrationCheckError> {
        saved.validate()?;
        if saved.purpose != ControlCheckPurpose::DeletionReplay || saved.destination != destination {
            return Err(MigrationCheckError::NotTrusted);
        }
        Ok(Self(saved))
    }

    /// The native receiver recovers this only from its authenticated journal.
    pub fn recover_retirement(
        saved: ControlCheckRequest,
        operation: RunId,
        destination: DeviceId,
    ) -> Result<Self, MigrationCheckError> {
        saved.validate()?;
        if saved.purpose != ControlCheckPurpose::PrimaryRetirement
            || saved.nonce != operation
            || saved.destination != destination
        {
            return Err(MigrationCheckError::NotTrusted);
        }
        Ok(Self(saved))
    }

    pub fn new(
        trusted_source: PrimaryPin,
        destination: DeviceId,
        archive: MigrationArchive,
        minimum: ControlFloor,
    ) -> Result<Self, MigrationCheckError> {
        Self::for_purpose(
            trusted_source,
            destination,
            archive,
            minimum,
            ControlCheckPurpose::Preflight,
        )
    }

    pub fn for_purpose(
        trusted_source: PrimaryPin,
        destination: DeviceId,
        archive: MigrationArchive,
        minimum: ControlFloor,
        purpose: ControlCheckPurpose,
    ) -> Result<Self, MigrationCheckError> {
        let request = ControlCheckRequest {
            schema_version: SCHEMA_VERSION,
            purpose,
            source: trusted_source,
            destination,
            nonce: RunId::new(),
            archive,
            minimum,
            expected_checkpoint: None,
        };
        request.validate()?;
        Ok(Self(request))
    }

    pub fn request(&self) -> &ControlCheckRequest {
        &self.0
    }

    pub fn verify(self, bytes: &[u8]) -> Result<VerifiedControlCheckpoint, MigrationCheckError> {
        if bytes.len() > MAX_PROOF_BYTES {
            return Err(MigrationCheckError::Invalid);
        }
        let proof: ControlAttestation =
            serde_json::from_slice(bytes).map_err(|_| MigrationCheckError::Invalid)?;
        if proof.request != self.0 {
            return Err(MigrationCheckError::NotTrusted);
        }
        let verifier = VerifyingKey::from_bytes(&self.0.source.public_key)
            .map_err(|_| MigrationCheckError::NotTrusted)?;
        let signature = URL_SAFE_NO_PAD
            .decode(proof.signature)
            .ok()
            .and_then(|bytes| Signature::from_slice(&bytes).ok())
            .ok_or(MigrationCheckError::NotTrusted)?;
        verifier
            .verify_strict(
                &signed_bytes(&proof.request, &proof.checkpoint)?,
                &signature,
            )
            .map_err(|_| MigrationCheckError::NotTrusted)?;
        proof.checkpoint.validate(&self.0)?;
        Ok(VerifiedControlCheckpoint {
            request: self.0,
            checkpoint: proof.checkpoint,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn migration_check_rejects_wrong_signer_tampering_and_cross_challenge_replay() {
        let device = DeviceId::new();
        let owner = EntityId::new();
        let key = ProfileKey::from_bytes(Uuid::new_v4(), [7; 32]);
        let source = PrimaryControlSigner::from_profile(&key, device, owner).unwrap();
        let checkpoint = ControlCheckpoint {
            watermark: MigrationWatermark {
                epochs: Epochs {
                    policy: 4,
                    deletion: 3,
                },
                memory_seq: 31,
            },
            policy_generation: 5,
            policy_sha256: "ab".repeat(32),
            deletion_sha256: "cd".repeat(32),
            source_rules_sha256: None,
        };
        let archive = MigrationArchive {
            backup_id: RunId::new(),
            manifest_sha256: "ef".repeat(32),
            watermark: MigrationWatermark {
                epochs: Epochs {
                    policy: 4,
                    deletion: 2,
                },
                memory_seq: 30,
            },
        };
        let minimum = ControlFloor {
            watermark: checkpoint.watermark.clone(),
            policy_generation: checkpoint.policy_generation,
        };
        let destination = DeviceId::new();
        let challenge = || {
            PendingControlCheck::new(
                source.pin().clone(),
                destination,
                archive.clone(),
                minimum.clone(),
            )
            .unwrap()
        };
        let requested = challenge();
        let proof = source
            .attest(requested.request(), &archive, checkpoint.clone())
            .unwrap();
        assert_eq!(
            challenge().verify(&proof).unwrap_err(),
            MigrationCheckError::NotTrusted
        );
        assert_eq!(requested.verify(&proof).unwrap().checkpoint(), &checkpoint);

        let requested = challenge();
        let mut forged: ControlAttestation = serde_json::from_slice(
            &source
                .attest(requested.request(), &archive, checkpoint.clone())
                .unwrap(),
        )
        .unwrap();
        let attack_key = SigningKey::from_bytes(&[9; 32]);
        forged.signature = URL_SAFE_NO_PAD.encode(
            attack_key
                .sign(&signed_bytes(&forged.request, &forged.checkpoint).unwrap())
                .to_bytes(),
        );
        assert_eq!(
            requested
                .verify(&serde_json::to_vec(&forged).unwrap())
                .unwrap_err(),
            MigrationCheckError::NotTrusted
        );

        let requested = challenge();
        let mut tampered: ControlAttestation = serde_json::from_slice(
            &source
                .attest(requested.request(), &archive, checkpoint.clone())
                .unwrap(),
        )
        .unwrap();
        tampered.checkpoint.deletion_sha256 = "31".repeat(32);
        assert_eq!(
            requested
                .verify(&serde_json::to_vec(&tampered).unwrap())
                .unwrap_err(),
            MigrationCheckError::NotTrusted
        );

        let requested = challenge();
        let mut substituted = archive.clone();
        substituted.manifest_sha256 = "42".repeat(32);
        assert_eq!(
            source
                .attest(requested.request(), &substituted, checkpoint.clone())
                .unwrap_err(),
            MigrationCheckError::NotTrusted
        );
        let mut older = checkpoint.clone();
        older.policy_generation -= 1;
        assert_eq!(
            source
                .attest(requested.request(), &archive, older)
                .unwrap_err(),
            MigrationCheckError::Stale
        );
        let mut older = checkpoint.clone();
        older.watermark.epochs.deletion -= 1;
        assert_eq!(
            source
                .attest(requested.request(), &archive, older)
                .unwrap_err(),
            MigrationCheckError::Stale
        );
        let replay = PendingControlCheck::for_purpose(
            source.pin().clone(),
            destination,
            archive.clone(),
            minimum.clone(),
            ControlCheckPurpose::DeletionReplay,
        )
        .unwrap();
        let replay_proof = source
            .attest(replay.request(), &archive, checkpoint.clone())
            .unwrap();
        let retirement = replay
            .verify(&replay_proof)
            .unwrap()
            .request_retirement()
            .unwrap();
        let request = retirement.request();
        assert_eq!(
            source
                .attest(request, &archive, checkpoint.clone())
                .unwrap_err(),
            MigrationCheckError::Invalid
        );
        let mut changed = checkpoint.clone();
        changed.watermark.memory_seq += 1;
        assert_eq!(
            source
                .certify_retirement::<MigrationCheckError>(request, &archive, changed, |_| {
                    panic!("changed checkpoint must never reach durable retirement");
                })
                .unwrap_err(),
            MigrationCheckError::Stale
        );
        assert_eq!(
            source
                .certify_retirement(request, &archive, checkpoint.clone(), |_| {
                    Err(MigrationCheckError::NotTrusted)
                })
                .unwrap_err(),
            MigrationCheckError::NotTrusted
        );
        let mut persisted = Vec::new();
        let proof = source
            .certify_retirement::<MigrationCheckError>(request, &archive, checkpoint, |bytes| {
                persisted.extend_from_slice(bytes);
                Ok(())
            })
            .unwrap();
        assert_eq!(proof, persisted);
        assert_eq!(
            retirement.verify(&proof).unwrap().purpose(),
            ControlCheckPurpose::PrimaryRetirement
        );
        assert!(matches!(
            PendingControlCheck::new(source.pin().clone(), device, archive, minimum),
            Err(MigrationCheckError::Invalid)
        ));
    }
}
