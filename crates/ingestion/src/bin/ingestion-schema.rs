fn main() {
    let schema = match std::env::args().nth(1).as_deref() {
        Some("evidence") => schemars::schema_for!(memoweave_ingestion::EvidenceContract),
        Some("representation") => schemars::schema_for!(memoweave_ingestion::RepresentationView),
        Some("versions")=>schemars::schema_for!(memoweave_ingestion::document_versions::VersionSnapshot),
        Some("canonical") => {
            schemars::schema_for!(memoweave_ingestion::canonical_links::CanonicalContract)
        }
        _ => schemars::schema_for!(memoweave_ingestion::SourceRecord),
    };
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
