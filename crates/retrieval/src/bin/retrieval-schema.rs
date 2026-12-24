fn main() {
    let context = std::env::args()
        .nth(1)
        .is_some_and(|x| x == "context-package");
    let schema = if context {
        schemars::schema_for!(memoweave_retrieval::ContextPackage)
    } else {
        schemars::schema_for!(memoweave_retrieval::QuerySpec)
    };
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
