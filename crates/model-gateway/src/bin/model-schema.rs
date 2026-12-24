fn main() {
    let kind = std::env::args().nth(1).unwrap_or_default();
    let schema = if kind == "manifest" {
        schemars::schema_for!(memoweave_model_gateway::ModelManifest)
    } else {
        schemars::schema_for!(memoweave_model_gateway::InferenceContract)
    };
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
