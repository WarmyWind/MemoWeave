use memoweave_sync::*;
#[test]
fn legacy_manifest_stays_compatible_and_audio_core_fields_cannot_claim_padding_as_core() {
    let fixtures: serde_json::Value =
        serde_json::from_str(include_str!("../../../specs/sync/wire-fixtures.json")).unwrap();
    let mut value = fixtures[3]["message"].clone();
    let raw = serde_json::to_vec(&value).unwrap();
    assert!(SyncMessage::decode(&raw).is_ok());
    value["required_features"]
        .as_array_mut()
        .unwrap()
        .push("audio-core-v1".into());
    value["body"]["manifest"]["audio_layout"] = serde_json::json!({"sample_rate":16000,"input_start":0,"input_end":32000,"core_start":2560,"core_end":29440,"quality":"normal"});
    value["body"]["known_storage_receipt"] =
        serde_json::json!("33333333-3333-4333-8333-333333333333");
    let decoded = SyncMessage::decode(&serde_json::to_vec(&value).unwrap()).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&decoded.encode().unwrap()).unwrap(),
        value
    );
    for field in ["sample_rate", "input_end", "core_start", "core_end"] {
        let mut bad = value.clone();
        bad["body"]["manifest"]["audio_layout"][field] =
            serde_json::json!(if field == "sample_rate" {
                48000
            } else if field == "input_end" {
                480001
            } else if field == "core_start" {
                30000
            } else {
                40000
            });
        assert!(
            SyncMessage::decode(&serde_json::to_vec(&bad).unwrap()).is_err(),
            "{field}"
        );
    }
    let mut unknown = value;
    unknown["body"]["manifest"]["audio_layout"]["transcript"] = "untrusted".into();
    assert!(SyncMessage::decode(&serde_json::to_vec(&unknown).unwrap()).is_err());
    println!(
        "SYN_AUDIO_CORE legacy_compatible=true padding_explicit=true invalid_geometry_rejected=4 unknown_body_rejected=true receipt_query_explicit=true"
    );
}
