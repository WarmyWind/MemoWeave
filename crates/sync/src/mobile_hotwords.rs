//! Authenticated LAN hotword dictionary sync contracts (`mobile-hotwords-v1`).
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MOBILE_HOTWORDS_FEATURE: &str = "mobile-hotwords-v1";
pub const MAX_MOBILE_HOTWORDS: usize = 512;
pub const MAX_MOBILE_HOTWORD_BYTES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileHotwordsSnapshotData {
    pub hotword_correction_enabled: bool,
    pub hotword_use_kb_names: bool,
    pub hotword_fuzzy_pinyin: bool,
    pub hotwords: Vec<String>,
    pub kb_term_count: u32,
    pub revision: u64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileHotwordsMutation {
    pub hotword_correction_enabled: bool,
    pub hotword_use_kb_names: bool,
    pub hotword_fuzzy_pinyin: bool,
    pub hotwords: Vec<String>,
    pub client_updated_at_ms: i64,
}

pub fn valid_mobile_hotword_entry(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && raw.len() <= MAX_MOBILE_HOTWORD_BYTES
        && trimmed.len() <= MAX_MOBILE_HOTWORD_BYTES
        && !raw.chars().any(char::is_control)
}

pub fn valid_mobile_hotwords(hotwords: &[String]) -> bool {
    hotwords.len() <= MAX_MOBILE_HOTWORDS
        && hotwords.iter().all(|w| valid_mobile_hotword_entry(w))
}

pub fn valid_mobile_hotwords_snapshot(data: &MobileHotwordsSnapshotData) -> bool {
    data.updated_at_ms >= 0 && valid_mobile_hotwords(&data.hotwords)
}

pub fn valid_mobile_hotwords_mutation(data: &MobileHotwordsMutation) -> bool {
    data.client_updated_at_ms >= 0 && valid_mobile_hotwords(&data.hotwords)
}
