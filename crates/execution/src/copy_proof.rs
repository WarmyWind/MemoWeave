//! Shared independent file observation. This proves a saved copy at one instant;
//! it conveys no input rights, work-stage registration or business completion.
use crate::{
    native_files::{FileIdentity, OutputRoot},
    verification::{ArtifactError, hash},
};
use memoweave_domain::Validate;
use zeroize::Zeroizing;

/// Opaque digest of a Core-supplied, currently authorized input snapshot. This
/// seal alone is not a file proof or a new grant. Do not serialize source text.
pub struct CopyInputSeal(String);
impl CopyInputSeal {
    pub fn sha256(&self) -> &str {
        &self.0
    }
}
pub fn seal_inputs(
    inputs: &impl serde::Serialize,
    live: &dyn Fn() -> bool,
) -> Result<CopyInputSeal, ArtifactError> {
    if !live() {
        return Err(ArtifactError::Stale);
    }
    let raw = Zeroizing::new(serde_json::to_vec(inputs).map_err(|_| ArtifactError::Verification)?);
    if raw.is_empty() || raw.len() > 2 << 20 {
        return Err(ArtifactError::Verification);
    }
    let seal = CopyInputSeal(hash(&raw));
    if !live() {
        return Err(ArtifactError::Stale);
    }
    Ok(seal)
}

/// Neither a model JSON object nor a deserialized receipt can construct this.
pub struct VerifiedCopy {
    leaf: String,
    identity: FileIdentity,
    sha256: String,
    bytes: Zeroizing<Vec<u8>>,
}
impl VerifiedCopy {
    pub fn leaf(&self) -> &str {
        &self.leaf
    }
    pub fn identity(&self) -> &FileIdentity {
        &self.identity
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}
/// Re-open the final name under an independently pinned root. Expected bytes
/// may originate in a draft; equality, identity and current authority are
/// checked here, and never accepted from the draft's success claim.
pub fn verify_copy(
    root: &OutputRoot,
    leaf: &str,
    expected_identity: &FileIdentity,
    expected: &[u8],
    live: &dyn Fn() -> bool,
) -> Result<VerifiedCopy, ArtifactError> {
    if !live() {
        return Err(ArtifactError::Stale);
    }
    if expected.is_empty() || expected.len() > 8 << 20 {
        return Err(ArtifactError::Verification);
    }
    let pin = root.pin()?;
    let (identity, actual) = pin.read(leaf)?;
    if !live() {
        return Err(ArtifactError::Stale);
    }
    if identity != *expected_identity || actual.as_slice() != expected {
        return Err(ArtifactError::Verification);
    }
    let proof = VerifiedCopy {
        leaf: leaf.to_owned(),
        identity,
        sha256: hash(&actual),
        bytes: actual,
    };
    if !live() {
        return Err(ArtifactError::Stale);
    }
    Ok(proof)
}

/// Core metadata for an already-created native tool copy. No Deserialize;
/// model tool results cannot reconstruct the independently opened file.
pub struct CopyRegistration<'a> {
    pub native_input_binding_sha256: Option<&'a str>,
    pub artifact: memoweave_domain::EntityId,
    pub run: memoweave_domain::RunId,
    pub action: memoweave_domain::RunId,
    pub context: &'a memoweave_retrieval::ContextPackage,
    pub scope_revision: memoweave_domain::RevisionRef,
    pub root_resource: memoweave_policy::Resource,
    pub format: crate::OutputFormat,
    pub created_at: memoweave_domain::TimeMark,
}

/// Standalone Pi copies do not manufacture an ExecutionRuntime preparation.
/// They use the same non-serializable VerifiedArtifact admission as prepared
/// drafts, with actual file bytes and a Core-owned input package.
pub fn bind_copy(
    proof: &VerifiedCopy,
    registration: CopyRegistration<'_>,
    live: &dyn Fn() -> bool,
) -> Result<crate::VerifiedArtifact, ArtifactError> {
    use memoweave_policy::{Channel, UseScope};
    let r = registration;
    if r.native_input_binding_sha256
        .is_some_and(|v| v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(ArtifactError::Verification);
    }
    if !live()
        || r.created_at.validate().is_err()
        || r.context.schema_version != 1
        || r.context.query_revision == 0
        || r.context.evidence.is_empty()
        || r.context.evidence.len() > 256
        || r.context.epochs.validate().is_err()
        || r.scope_revision.number == 0
        || r.root_resource.channel != Channel::OutputDirectory
        || r.root_resource.id.is_empty()
        || matches!(r.context.use_scope,UseScope::RunOnly {run_id} if run_id!=r.run)
    {
        return Err(ArtifactError::Stale);
    }
    match r.format {
        crate::OutputFormat::Markdown => {
            std::str::from_utf8(proof.bytes()).map_err(|_| ArtifactError::Verification)?;
        }
        crate::OutputFormat::Docx => {
            memoweave_reporting::readback_docx(proof.bytes())
                .map_err(|_| ArtifactError::Verification)?;
        }
    }
    let inputs = seal_inputs(r.context, live)?;
    let receipt = crate::ArtifactReceipt {
        artifact: r.artifact,
        run: r.run,
        action: r.action,
        input_package: r.context.package_id,
        input_binding_sha256: Some(inputs.sha256().to_owned()),
        native_input_binding_sha256: r.native_input_binding_sha256.map(str::to_owned),
        scope_revision: r.scope_revision,
        format: r.format,
        leaf_name: proof.leaf.clone(),
        root_resource: r.root_resource,
        file_identity: proof.identity.clone(),
        sha256: proof.sha256.clone(),
        bytes: proof.bytes.len() as u64,
        verified_at: r.created_at.clone(),
        created_at: Some(r.created_at),
    };
    if !live() {
        return Err(ArtifactError::Stale);
    }
    Ok(crate::VerifiedArtifact::from_copy_receipt(receipt))
}
