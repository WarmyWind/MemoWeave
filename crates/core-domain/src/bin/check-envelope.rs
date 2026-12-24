use memoweave_domain::{EventEnvelope, Validate};
use std::io::{self, BufRead};
fn main() {
    for line in io::stdin().lock().lines() {
        let result = match line {
            Ok(s) => match serde_path_to_error::deserialize::<_, EventEnvelope>(
                &mut serde_json::Deserializer::from_str(&s),
            ) {
                Ok(event) => event
                    .validate()
                    .map(|_| serde_json::to_value(event).unwrap())
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            },
            Err(e) => Err(e.to_string()),
        };
        let value = match result {
            Ok(value) => serde_json::json!({"ok":true,"value":value}),
            Err(error) => serde_json::json!({"ok":false,"error":error}),
        };
        println!("{value}");
    }
}
