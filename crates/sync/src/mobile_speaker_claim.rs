//! Authenticated LAN audio speaker claim sync contracts (`mobile-speaker-claim-v1`).
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MOBILE_SPEAKER_CLAIM_FEATURE: &str = "mobile-speaker-claim-v1";
pub const MAX_SPEAKER_CLAIM_SOURCE_ID_BYTES: usize = 256;
pub const MAX_SPEAKER_CLAIM_PERSON_NAME_BYTES: usize = 128;
pub const MAX_SPEAKER_CLAIM_CLUSTER_ID_BYTES: usize = 128;
pub const MAX_SPEAKER_CLAIM_MESSAGE_BYTES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileSpeakerClaimRequest {
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_cluster_id: Option<String>,
    pub person_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enroll_voiceprint: Option<bool>,
    pub claimed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileSpeakerClaimAckData {
    pub applied: bool,
    pub source_id: String,
    pub speaker_label: String,
    pub updated_units: u32,
    pub enrolled_voiceprint: bool,
    pub message: String,
}

fn has_control(raw: &str) -> bool {
    raw.chars().any(char::is_control)
}

pub fn valid_speaker_claim_source_id(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && !has_control(raw)
        && raw.len() <= MAX_SPEAKER_CLAIM_SOURCE_ID_BYTES
        && trimmed.len() <= MAX_SPEAKER_CLAIM_SOURCE_ID_BYTES
}

pub fn valid_speaker_claim_person_name(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && !has_control(raw)
        && raw.len() <= MAX_SPEAKER_CLAIM_PERSON_NAME_BYTES
        && trimmed.chars().count() <= 80
}

pub fn valid_speaker_claim_cluster_id(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && !has_control(raw)
        && raw.len() <= MAX_SPEAKER_CLAIM_CLUSTER_ID_BYTES
}

pub fn valid_speaker_claim_message(raw: &str) -> bool {
    !has_control(raw) && raw.len() <= MAX_SPEAKER_CLAIM_MESSAGE_BYTES
}

pub fn valid_speaker_claim_label(raw: &str, applied: bool) -> bool {
    !has_control(raw)
        && raw.len() <= MAX_SPEAKER_CLAIM_PERSON_NAME_BYTES
        && (!applied || !raw.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{FEATURES, SyncBody, SyncMessage};
    use memoweave_domain::{DeviceId, RunId, TimeMark};

    #[test]
    fn mobile_speaker_claim_wire_contract_validates_and_serializes_exact_keys() {
        let req_id = RunId::new();
        let mut features: Vec<String> = FEATURES.iter().map(|s| (*s).into()).collect();
        features.push(MOBILE_SPEAKER_CLAIM_FEATURE.into());
        let msg = SyncMessage {
            schema_version: 1,
            message_id: RunId::new(),
            session_id: RunId::new(),
            device_id: DeviceId::new(),
            required_features: features.clone(),
            body: SyncBody::MobileSpeakerClaim {
                request_id: req_id,
                source_id: "dev:stream:1".into(),
                unit_index: Some(0),
                speaker_cluster_id: Some("spk-1".into()),
                person_name: "林知微".into(),
                enroll_voiceprint: Some(true),
                claimed_at_ms: 1_800_000_000_000,
            },
        };
        let encoded = msg.encode().unwrap();
        let decoded = SyncMessage::decode(&encoded).unwrap();
        assert!(matches!(decoded.body, SyncBody::MobileSpeakerClaim { .. }));

        let ack = SyncMessage {
            schema_version: 1,
            message_id: RunId::new(),
            session_id: RunId::new(),
            device_id: DeviceId::new(),
            required_features: features,
            body: SyncBody::MobileSpeakerClaimAck {
                request_id: req_id,
                as_of: TimeMark {
                    utc: chrono::Utc::now(),
                    original_timezone: "UTC".into(),
                    uncertainty_ms: 1,
                },
                applied: true,
                source_id: "dev:stream:1".into(),
                speaker_label: "林知微".into(),
                updated_units: 2,
                enrolled_voiceprint: false,
                message: "ok".into(),
            },
        };
        let v = serde_json::to_value(&ack).unwrap();
        let body_obj = v["body"].as_object().unwrap();
        assert_eq!(body_obj["kind"], "mobile_speaker_claim_ack");
        assert_eq!(body_obj.len(), 9);
        assert!(SyncMessage::decode(&ack.encode().unwrap()).is_ok());
    }
}
