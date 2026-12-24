fn main() {
    if std::env::args()
        .nth(1)
        .is_some_and(|value| value == "transitions")
    {
        println!(
            "{}",
            serde_json::to_string_pretty(&memoweave_tasks::transition_rules()).unwrap()
        );
        return;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&schemars::schema_for!(memoweave_tasks::Task)).unwrap()
    );
}
