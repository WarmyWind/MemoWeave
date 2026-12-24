fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let schema = if mode == "feedback" {
        schemars::schema_for!(memoweave_memory::feedback::FeedbackContract)
    } else if mode == "proposals" {
        schemars::schema_for!(memoweave_memory::MemoryProposal)
    } else {
        schemars::schema_for!(memoweave_memory::ClaimRevision)
    };
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
