fn main() {
    let schema = if std::env::args().nth(1).as_deref() == Some("chunk") {
        schemars::schema_for!(memoweave_capture_audio_windows::AudioChunkMetadata)
    } else {
        schemars::schema_for!(memoweave_capture_audio_windows::ingest::StoredCaptureMetadata)
    };
    println!("{}", serde_json::to_string_pretty(&schema).unwrap());
}
