//! Content-free chat turn token usage, latency, and warm-reuse telemetry (`KBG/7`).
use crate::kb_store::{KbStore, now_ms};
use chrono::{DateTime, Duration, TimeZone, Utc};
use memoweave_desktop::{
    UiError, UsageDailyBucket, UsageHarnessBucket, UsageTelemetrySummary, error,
};
use memoweave_domain::RunId;
use memoweave_storage::rusqlite;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub(crate) struct TurnTelemetryRecord {
    pub harness: String,
    pub model: String,
    pub reasoning: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub latency_ms: u64,
    pub succeeded: bool,
    pub warm_reused: bool,
    pub occurred_ms: Option<i64>,
}

fn clean_meta(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect();
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned
    }
}

fn shanghai_date(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(Utc::now)
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d")
        .to_string()
}

pub(crate) fn median_u64(values: &mut [u64]) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        values[mid - 1].saturating_add(values[mid]) / 2
    }
}

fn storage_err() -> UiError {
    error("telemetry_unavailable", "对话用量与延迟统计暂不可用。")
}

#[derive(Default)]
struct BucketAcc {
    turns: u64,
    succeeded: u64,
    warm_reused: u64,
    input_tokens: u64,
    output_tokens: u64,
    latencies: Vec<u64>,
}

impl BucketAcc {
    fn push(&mut self, inp: u64, out: u64, lat: u64, ok: bool, warm: bool) {
        self.turns += 1;
        if ok {
            self.succeeded += 1;
        }
        if warm {
            self.warm_reused += 1;
        }
        self.input_tokens = self.input_tokens.saturating_add(inp);
        self.output_tokens = self.output_tokens.saturating_add(out);
        self.latencies.push(lat);
    }
}

impl KbStore {
    pub(crate) fn record_turn_telemetry(&self, rec: &TurnTelemetryRecord) -> Result<(), UiError> {
        let occurred_ms = rec.occurred_ms.unwrap_or_else(now_ms);
        let occurred_date = shanghai_date(occurred_ms);
        let id = format!("tel-{}", RunId::new());
        let harness = clean_meta(&rec.harness, "unknown");
        let model = clean_meta(&rec.model, "unknown");
        let reasoning = clean_meta(&rec.reasoning, "");
        let inp = rec.input_tokens.min(i64::MAX as u64) as i64;
        let out = rec.output_tokens.min(i64::MAX as u64) as i64;
        let lat = rec.latency_ms.min(i64::MAX as u64) as i64;
        let ok = i32::from(rec.succeeded);
        let warm = i32::from(rec.warm_reused);
        self.commit_kbg("record_turn_telemetry", &(&id, &occurred_date, occurred_ms), |tx| {
            tx.execute(
                "INSERT INTO kbg_turn_telemetry(id,occurred_date,occurred_ms,harness,model,reasoning,input_tokens,output_tokens,latency_ms,succeeded,warm_reused)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                rusqlite::params![id, occurred_date, occurred_ms, harness, model, reasoning, inp, out, lat, ok, warm],
            )?;
            Ok(serde_json::json!({"id": id}))
        })?;
        Ok(())
    }

    pub(crate) fn query_usage_telemetry(
        &self,
        days: Option<u32>,
        anchor_ms: Option<i64>,
    ) -> Result<UsageTelemetrySummary, UiError> {
        let window_days = days.unwrap_or(14).clamp(1, 90);
        let now_dt = DateTime::<Utc>::from_timestamp_millis(anchor_ms.unwrap_or_else(now_ms))
            .unwrap_or_else(Utc::now)
            .with_timezone(&chrono_tz::Asia::Shanghai);
        let start_date = (now_dt.date_naive() - Duration::days(i64::from(window_days - 1)))
            .format("%Y-%m-%d")
            .to_string();
        let end_date = now_dt.date_naive().format("%Y-%m-%d").to_string();
        let rows = self
            .storage_reader()
            .query(|db| {
                db.query_map(
                    "SELECT occurred_date,harness,model,input_tokens,output_tokens,latency_ms,succeeded,warm_reused
                     FROM kbg_turn_telemetry
                     WHERE occurred_date >= ?1 AND occurred_date <= ?2
                     ORDER BY occurred_ms ASC",
                    rusqlite::params![start_date, end_date],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, i64>(3)?.max(0) as u64,
                            r.get::<_, i64>(4)?.max(0) as u64,
                            r.get::<_, i64>(5)?.max(0) as u64,
                            r.get::<_, i32>(6)? != 0,
                            r.get::<_, i32>(7)? != 0,
                        ))
                    },
                )
            })
            .map_err(|_| storage_err())?;
        let mut total = BucketAcc::default();
        let mut by_day: BTreeMap<String, BucketAcc> = BTreeMap::new();
        let mut by_harness: BTreeMap<(String, String), BucketAcc> = BTreeMap::new();
        for (date, harness, model, inp, out, lat, ok, warm) in rows {
            total.push(inp, out, lat, ok, warm);
            by_day.entry(date).or_default().push(inp, out, lat, ok, warm);
            by_harness
                .entry((harness, model))
                .or_default()
                .push(inp, out, lat, ok, warm);
        }
        let daily = by_day
            .into_iter()
            .map(|(date, mut a)| UsageDailyBucket {
                date,
                turns: a.turns,
                succeeded_turns: a.succeeded,
                warm_reused_turns: a.warm_reused,
                input_tokens: a.input_tokens,
                output_tokens: a.output_tokens,
                median_latency_ms: median_u64(&mut a.latencies),
            })
            .collect();
        let mut harnesses: Vec<UsageHarnessBucket> = by_harness
            .into_iter()
            .map(|((harness, model), mut a)| UsageHarnessBucket {
                harness,
                model,
                turns: a.turns,
                succeeded_turns: a.succeeded,
                warm_reused_turns: a.warm_reused,
                input_tokens: a.input_tokens,
                output_tokens: a.output_tokens,
                median_latency_ms: median_u64(&mut a.latencies),
            })
            .collect();
        harnesses.sort_by(|a, b| {
            b.turns
                .cmp(&a.turns)
                .then_with(|| a.harness.cmp(&b.harness))
                .then_with(|| a.model.cmp(&b.model))
        });
        let _ = chrono_tz::Asia::Shanghai.from_local_datetime(&now_dt.naive_local());
        Ok(UsageTelemetrySummary {
            days: window_days,
            total_turns: total.turns,
            succeeded_turns: total.succeeded,
            warm_reused_turns: total.warm_reused,
            total_input_tokens: total.input_tokens,
            total_output_tokens: total.output_tokens,
            median_latency_ms: median_u64(&mut total.latencies),
            daily,
            by_harness: harnesses,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_root::DesktopRoot;
    use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest};

    #[test]
    fn records_aggregates_median_latency_warm_reuse_window_and_zero_prompt_columns() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetMemorySettings {},
            })
            .unwrap()
        else { panic!() };
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        })
        .unwrap();
        let kb = root.kb_store_for_test();
        let anchor = chrono::Utc::now().timestamp_millis();
        let day_ms = 86_400_000i64;
        // 3 turns inside 14-day window + 1 old turn 30 days ago (excluded from 14d, included in 45d)
        for rec in [
            TurnTelemetryRecord {
                harness: "pi".into(),
                model: "gemini-4-neon".into(),
                reasoning: "medium".into(),
                input_tokens: 1200,
                output_tokens: 300,
                latency_ms: 1500,
                succeeded: true,
                warm_reused: false,
                occurred_ms: Some(anchor - day_ms),
            },
            TurnTelemetryRecord {
                harness: "pi".into(),
                model: "gemini-4-neon".into(),
                reasoning: "medium".into(),
                input_tokens: 800,
                output_tokens: 200,
                latency_ms: 500,
                succeeded: true,
                warm_reused: true,
                occurred_ms: Some(anchor),
            },
            TurnTelemetryRecord {
                harness: "builtin_pi".into(),
                model: "qwen3".into(),
                reasoning: "".into(),
                input_tokens: 400,
                output_tokens: 0,
                latency_ms: 2500,
                succeeded: false,
                warm_reused: false,
                occurred_ms: Some(anchor),
            },
            TurnTelemetryRecord {
                harness: "hermes".into(),
                model: "gemini-4-neon".into(),
                reasoning: "high".into(),
                input_tokens: 9999,
                output_tokens: 1111,
                latency_ms: 9000,
                succeeded: true,
                warm_reused: false,
                occurred_ms: Some(anchor - 30 * day_ms),
            },
        ] {
            kb.record_turn_telemetry(&rec).unwrap();
        }
        // Verify schema has ZERO prompt/answer text columns.
        let ddl = crate::kb_store::turn_telemetry_migration().sql.to_ascii_lowercase();
        assert!(!ddl.contains("prompt") && !ddl.contains("answer") && !ddl.contains("markdown"));
        let row_count: i64 = kb
            .storage_reader()
            .query(|db| db.query_row("SELECT COUNT(*) FROM kbg_turn_telemetry", [], |r| r.get(0)))
            .unwrap();
        assert_eq!(row_count, 4);

        let DesktopView::UsageTelemetry { summary } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetUsageTelemetry { days: Some(14) },
            })
            .unwrap()
        else {
            panic!("expected UsageTelemetry");
        };
        assert_eq!(summary.days, 14);
        assert_eq!(summary.total_turns, 3);
        assert_eq!(summary.succeeded_turns, 2);
        assert_eq!(summary.warm_reused_turns, 1);
        assert_eq!(summary.total_input_tokens, 2400);
        assert_eq!(summary.total_output_tokens, 500);
        assert_eq!(summary.median_latency_ms, 1500); // median([500, 1500, 2500]) = 1500
        assert_eq!(summary.daily.len(), 2);
        assert_eq!(summary.by_harness.len(), 2);
        assert_eq!(summary.by_harness[0].harness, "pi");
        assert_eq!(summary.by_harness[0].warm_reused_turns, 1);
        assert_eq!(summary.by_harness[0].median_latency_ms, 1000); // median([500, 1500])

        // 45-day window includes the older hermes turn too
        let s45 = kb.query_usage_telemetry(Some(45), Some(anchor)).unwrap();
        assert_eq!(s45.total_turns, 4);
        assert_eq!(s45.total_input_tokens, 12399);
    }
}
