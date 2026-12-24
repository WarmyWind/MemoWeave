fn main() {
    let schema = match std::env::args().nth(1).as_deref() {
        Some("segments") => schemars::schema_for!(memoweave_speech::AudioSegment),
        Some("capabilities") => schemars::schema_for!(memoweave_speech::AsrCapabilities),
        _ => schemars::schema_for!(memoweave_speech::SpeechContract),
    };
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
