//! Independent post-exit readback of an explicitly generated public benchmark.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use memoweave_domain::*;
    use memoweave_ingestion::*;
    use memoweave_policy::UseScope;
    use memoweave_storage::*;
    use sha2::{Digest, Sha256};
    use std::{path::PathBuf, sync::Arc};
    let folder = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("benchmark folder required")?,
    )
    .canonicalize()?;
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    if !folder.starts_with(workspace.join(".local")) {
        return Err("expected owned public benchmark folder".into());
    }
    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join("benchmark-profile.json"))?)?;
    if meta["schema_version"] != 1
        || meta["public_fixture"] != true
        || !folder.join("keys/profile-key.dpapi").is_file()
    {
        return Err("no durable public benchmark profile".into());
    }
    let profile = serde_json::from_value(meta["id"].clone())?;
    let key = ProfileKey::load_or_create_dpapi(&folder.join("keys"), profile)?;
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration())?;
    let db = Storage::open(folder.join("continuous.db"), key.database_key()?, &registry)?;
    let sources = SourceStore::new(
        db.module_writer("ING")?,
        db.read_view(),
        Arc::new(BlobStore::new(folder.join("blobs"), &key)?),
        Arc::new(|r, _| {
            r.kind == SourceKind::SystemAudio
                && r.resource.id == "actual-public-continuous-process"
                && r.use_scope == UseScope::LongTerm
        }),
    );
    let records = db.read_view().query(|c| {
        c.query_map("SELECT current_json FROM ing_sources", [], |r| {
            r.get::<_, String>(0)
        })
    })?;
    let mut bytes = 0u64;
    let mut count = 0;
    for json in records {
        let record: SourceRecord = serde_json::from_str(&json)?;
        let raw = zeroize::Zeroizing::new(sources.raw_bytes(&record.source, &UseScope::LongTerm)?);
        if format!("{:x}", Sha256::digest(&raw[..])) != record.content_sha256
            || raw.len() as u64 != record.content_bytes
        {
            return Err("independent source readback mismatch".into());
        }
        bytes += raw.len() as u64;
        count += 1;
    }
    let result = serde_json::json!({"actual_new_process_sqlcipher_dpapi_blob_readback":true,"public_fixture":true,"sources":count,"verified_raw_bytes":bytes,"plaintext_logged":false,"scope":"Independent cold profile/raw readback only; not ASR quality or natural capture."});
    std::fs::write(
        folder.join("cold-readback.json"),
        serde_json::to_vec_pretty(&result)?,
    )?;
    println!("{result}");
    Ok(())
}
#[cfg(not(windows))]
fn main() {}
