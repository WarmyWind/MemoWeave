use memoweave_domain::EventEnvelope;
use schemars::schema_for;
fn main() {
    let value = serde_json::to_value(schema_for!(EventEnvelope)).unwrap();
    println!("{}", serde_json::to_string_pretty(&value).unwrap());
}
