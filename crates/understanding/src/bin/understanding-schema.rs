fn main() {
    let mode = std::env::args().nth(1);
    let schema = match mode.as_deref() {
        Some("context") => schemars::schema_for!(memoweave_understanding::ContextSnapshot),
        Some("import-analysis") => {
            schemars::schema_for!(memoweave_understanding::import_analysis::ImportAnalysis)
        }
        _ => schemars::schema_for!(memoweave_understanding::WorkEventProposal),
    };
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
