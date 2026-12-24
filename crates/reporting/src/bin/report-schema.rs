fn main() {
    let schema = match std::env::args().nth(1).as_deref() {
        Some("report-ast") => schemars::schema_for!(memoweave_reporting::ReportAst),
        Some("body-version") => schemars::schema_for!(memoweave_reporting::ReportBodyVersion),
        Some("basis-version") => schemars::schema_for!(memoweave_reporting::ReportBasisVersion),
        Some("disk-version") => schemars::schema_for!(memoweave_reporting::ReportDiskVersion),
        _ => schemars::schema_for!(memoweave_reporting::FactSheet),
    };
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
