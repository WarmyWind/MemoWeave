//! A source's terminal journal travels with the original directory. A separate
//! Windows-user anchor protects existing copies of the same DPAPI profile.
use super::{ProfileError, local, publication::PublishedPrimary};
use memoweave_storage::{ProfileKey, ProtectedDocument};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
};

pub(super) fn policy_document(
    key: &ProfileKey,
    directory: &Path,
) -> Result<ProtectedDocument, ProfileError> {
    key.protected_document(directory.join("policy.aead"), "POL-intents")
        .map_err(|_| ProfileError::Authentication)
}

fn host_document(key: &ProfileKey) -> Result<ProtectedDocument, ProfileError> {
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }
        .map_err(|_| ProfileError::ControlRecoveryRequired)?;
    let base = unsafe { raw.to_string() };
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    let base = PathBuf::from(base.map_err(|_| ProfileError::ControlRecoveryRequired)?);
    if !local(&base) {
        return Err(ProfileError::ControlRecoveryRequired);
    }
    let identity = key
        .derive("memoweave/primary-retirement-anchor/v1")
        .map_err(|_| ProfileError::Authentication)?;
    let name = format!("{:x}.aead", Sha256::digest(identity.as_slice()));
    key.protected_document(
        base.join("MemoWeave")
            .join("primary-retirements")
            .join(name),
        "OPS-primary-retirement-v1",
    )
    .map_err(|_| ProfileError::Authentication)
}

pub(super) fn ensure_policy_active(policy: &ProtectedDocument) -> Result<(), ProfileError> {
    if memoweave_policy::primary_retirement(policy)
        .map_err(|_| ProfileError::ControlRecoveryRequired)?
        .is_some()
    {
        return Err(ProfileError::PrimaryRetired);
    }
    Ok(())
}

pub(super) enum HostAnchor {
    Retirement([u8; 32]),
    Activation(Box<PublishedPrimary>),
}

fn read_anchor(document: &ProtectedDocument) -> Result<Option<HostAnchor>, ProfileError> {
    let Some(bytes) = document
        .read()
        .map_err(|_| ProfileError::ControlRecoveryRequired)?
    else {
        return Ok(None);
    };
    if let Ok(digest) = bytes.as_slice().try_into() {
        return Ok(Some(HostAnchor::Retirement(digest)));
    }
    let activation =
        serde_json::from_slice(&bytes).map_err(|_| ProfileError::ControlRecoveryRequired)?;
    Ok(Some(HostAnchor::Activation(Box::new(activation))))
}

pub(super) fn host_anchor(key: &ProfileKey) -> Result<Option<HostAnchor>, ProfileError> {
    read_anchor(&host_document(key)?)
}

/// Use the same Windows-user file older builds already treat as terminal.
/// A stale receiver can no longer open as primary, even from another folder.
pub(super) fn persist_activation(
    key: &ProfileKey,
    activation: &PublishedPrimary,
    live: &dyn Fn() -> bool,
) -> Result<(), ProfileError> {
    let document = host_document(key)?;
    match read_anchor(&document)? {
        Some(HostAnchor::Activation(previous)) if *previous == *activation => Ok(()),
        Some(_) => Err(ProfileError::ControlRecoveryRequired),
        None => {
            let bytes = serde_json::to_vec(activation)
                .map_err(|_| ProfileError::ControlRecoveryRequired)?;
            document
                .write_checked(&bytes, live)
                .map_err(|_| ProfileError::ControlRecoveryRequired)
        }
    }
}

/// Called while both source locks are held. An activated primary can itself
/// retire using its selected policy journal and exact current host binding.
pub(super) fn persist_host_anchor(
    key: &ProfileKey,
    receipt: &[u8],
    active: Option<&PublishedPrimary>,
) -> Result<(), ProfileError> {
    let document = host_document(key)?;
    let digest: [u8; 32] = Sha256::digest(receipt).into();
    match read_anchor(&document)? {
        Some(HostAnchor::Retirement(existing)) if existing == digest => Ok(()),
        Some(HostAnchor::Activation(existing)) if Some(existing.as_ref()) == active => document
            .write(&digest)
            .map_err(|_| ProfileError::ControlRecoveryRequired),
        Some(_) => Err(ProfileError::ControlRecoveryRequired),
        None if active.is_none() => document
            .write(&digest)
            .map_err(|_| ProfileError::ControlRecoveryRequired),
        None => Err(ProfileError::ControlRecoveryRequired),
    }
}
