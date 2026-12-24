//! Authenticated LAN perception schedule sync contracts (`mobile-schedule-v1`).
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MOBILE_SCHEDULE_FEATURE: &str = "mobile-schedule-v1";
pub const MAX_MOBILE_SCHEDULES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileScheduleRule {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    /// ISO weekdays: `1 = Monday .. 7 = Sunday`.
    pub days_of_week: Vec<u8>,
    /// Local wall-clock `"HH:mm"`.
    pub start_hm: String,
    /// Local wall-clock `"HH:mm"`; when `start_hm > end_hm`, wraps past midnight.
    pub end_hm: String,
    /// Filtered to `"audio"` or `"both"` when synced to Android.
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileScheduleSnapshotData {
    pub schedule_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snooze_until_ms: Option<i64>,
    pub schedules: Vec<MobileScheduleRule>,
    pub revision: u64,
    pub updated_at_ms: i64,
}

pub fn valid_hm(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return false;
    }
    let Ok(h) = value[0..2].parse::<u8>() else {
        return false;
    };
    let Ok(m) = value[3..5].parse::<u8>() else {
        return false;
    };
    h <= 23 && m <= 59
}

pub fn valid_mobile_schedule_rules(rules: &[MobileScheduleRule]) -> bool {
    rules.len() <= MAX_MOBILE_SCHEDULES
        && rules.iter().all(|r| {
            !r.id.trim().is_empty()
                && r.id.len() <= 128
                && !r.label.trim().is_empty()
                && r.label.len() <= 128
                && !r.days_of_week.is_empty()
                && r.days_of_week.len() <= 7
                && r.days_of_week.iter().all(|d| (1..=7).contains(d))
                && valid_hm(&r.start_hm)
                && valid_hm(&r.end_hm)
                && matches!(r.scope.as_str(), "audio" | "both")
        })
}

pub fn valid_mobile_schedule_snapshot(data: &MobileScheduleSnapshotData) -> bool {
    data.snooze_until_ms.is_none_or(|ts| ts >= 0)
        && data.updated_at_ms >= 0
        && valid_mobile_schedule_rules(&data.schedules)
}
