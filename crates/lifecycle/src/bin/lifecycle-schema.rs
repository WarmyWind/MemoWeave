fn main() {
    let schema = match std::env::args().nth(1).as_deref() {
        Some("retention") => serde_json::to_value(schemars::schema_for!(
            memoweave_lifecycle::retention::RetentionPreview
        )),
        Some("temporary") => serde_json::to_value(schemars::schema_for!(
            memoweave_lifecycle::temporary_scope::TemporaryRun
        )),
        Some("portable-object") => serde_json::to_value(schemars::schema_for!(
            memoweave_domain::ports::PortableObject
        )),
        Some("export-manifest") => {
            serde_json::to_value(schemars::schema_for!(memoweave_lifecycle::ExportManifest))
        }
        Some("export-progress") => {
            serde_json::to_value(schemars::schema_for!(memoweave_lifecycle::ExportProgress))
        }
        _ => serde_json::to_value(schemars::schema_for!(memoweave_lifecycle::LifecyclePreview)),
    }
    .unwrap();
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
