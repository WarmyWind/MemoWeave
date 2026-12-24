fn main() {
    let schema = if std::env::args().nth(1).as_deref() == Some("controls") {
        schemars::schema_for!(memoweave_policy::ControlContract)
    } else {
        schemars::schema_for!(memoweave_policy::PolicyContract)
    };
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
