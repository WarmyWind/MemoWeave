fn main() {
    let name = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "procedure".into());
    let schema = match name.as_str() {
        "procedure" => schemars::schema_for!(memoweave_procedures::Procedure),
        "draft" => schemars::schema_for!(memoweave_procedures::ProcedureDraft),
        "applicability" => schemars::schema_for!(memoweave_procedures::Applicability),
        _ => panic!("unsupported schema name"),
    };
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
