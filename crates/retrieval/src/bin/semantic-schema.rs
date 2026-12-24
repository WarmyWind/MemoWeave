use memoweave_retrieval::{index_generation::GenerationPlan, semantic::*};
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct SemanticContract {
    generation: GenerationPlan,
    index: SemanticIndexRequest,
    query: SemanticQuery,
    result: SemanticResult,
}
fn main() {
    println!(
        "{}",
        serde_json::to_string_pretty(&schemars::schema_for!(SemanticContract)).unwrap()
    );
}
