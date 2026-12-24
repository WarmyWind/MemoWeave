//! Scope-checked stable ID pagination. Calendar counts logical work events, never raw screenshots/audio chunks.
use chrono::{Datelike, NaiveDate, TimeZone};
use chrono_tz::Tz;
use memoweave_domain::*;
use memoweave_policy::UseScope;
use memoweave_understanding::outcomes::OutcomeStore;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

#[derive(Debug, thiserror::Error)]
pub enum TimelineError {
    #[error("invalid date or cursor")]
    Invalid,
    #[error("timeline scope unavailable")]
    Unavailable,
    #[error("snapshot expired; refresh explicitly")]
    Expired,
}
#[derive(Clone)]
pub struct TimelineAuthority {
    pub scope: UseScope,
    pub epochs: Epochs,
    pub now: TimeMark,
    pub memory_seq: u64,
    pub allowed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkTimelineItem {
    pub id: EntityId,
    pub occurred: OccurrenceTime,
    pub stage: String,
    pub extent: String,
    pub known_at: TimeMark,
    pub logical_action: RunId,
}
/// Native activities are backed by their owning durable ledger. They are not
/// model-generated work outcomes and never inherit business completion claims.
pub trait NativeTimelineSource: Send + Sync {
    fn range(
        &self,
        range: &TimeRange,
        state: &TimelineAuthority,
    ) -> Result<Vec<WorkTimelineItem>, TimelineError>;
    fn item(
        &self,
        id: EntityId,
        state: &TimelineAuthority,
    ) -> Result<Option<WorkTimelineItem>, TimelineError>;
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkTimelinePage {
    pub date: String,
    pub snapshot_id: RunId,
    pub snapshot_watermark: u64,
    pub items: Vec<WorkTimelineItem>,
    pub next_cursor: Option<String>,
    pub unavailable_count: u32,
    pub unknown_time_count: u32,
    pub coverage_known: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkCalendarDay {
    pub date: String,
    pub records: u32,
    pub coverage_known: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkCalendarSnapshot {
    pub days: Vec<WorkCalendarDay>,
    pub watermark: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineChanges {
    pub new_count: u32,
    pub unavailable_ids: Vec<EntityId>,
}
struct Snapshot {
    date: String,
    ids: Vec<EntityId>,
    logical_actions: BTreeSet<RunId>,
    scope: UseScope,
    epochs: Epochs,
    watermark: u64,
    expires: chrono::DateTime<chrono::Utc>,
    unknown: u32,
}
#[derive(Default)]
struct Cache {
    snapshots: BTreeMap<RunId, Snapshot>,
    cursors: BTreeMap<String, (RunId, usize)>,
}
pub struct TimelineService {
    outcomes: Arc<OutcomeStore>,
    authority: Arc<dyn Fn() -> TimelineAuthority + Send + Sync>,
    zone: Tz,
    cache: Mutex<Cache>,
    native: Option<Arc<dyn NativeTimelineSource>>,
}
impl TimelineService {
    pub fn today(&self) -> Result<String, TimelineError> {
        Ok(self
            .current()?
            .now
            .utc
            .with_timezone(&self.zone)
            .date_naive()
            .to_string())
    }
    pub fn timezone(&self) -> String {
        self.zone.to_string()
    }
    pub fn locate(&self, id: EntityId) -> Result<(String, String), TimelineError> {
        let state = self.current()?;
        let record = self.record(id, &state).ok_or(TimelineError::Unavailable)?;
        let at = Self::time(&record).ok_or(TimelineError::Unavailable)?;
        let date = at.with_timezone(&self.zone).date_naive().to_string();
        let page = self.page(&date, None)?;
        let mut cache = self.cache.lock().map_err(|_| TimelineError::Unavailable)?;
        let snapshot = cache
            .snapshots
            .get(&page.snapshot_id)
            .ok_or(TimelineError::Expired)?;
        let index = snapshot
            .ids
            .iter()
            .position(|candidate| *candidate == id)
            .ok_or(TimelineError::Unavailable)?;
        if cache.cursors.len() >= 4096 {
            return Err(TimelineError::Unavailable);
        }
        let cursor = RunId::new().to_string();
        cache
            .cursors
            .insert(cursor.clone(), (page.snapshot_id, index / 30 * 30));
        Ok((date, cursor))
    }
    pub fn new(
        outcomes: Arc<OutcomeStore>,
        timezone: &str,
        authority: Arc<dyn Fn() -> TimelineAuthority + Send + Sync>,
    ) -> Result<Self, TimelineError> {
        let zone = timezone.parse().map_err(|_| TimelineError::Invalid)?;
        Ok(Self {
            outcomes,
            authority,
            zone,
            cache: Mutex::new(Cache::default()),
            native: None,
        })
    }
    pub fn with_native_activity(mut self, native: Arc<dyn NativeTimelineSource>) -> Self {
        self.native = Some(native);
        self
    }
    fn current(&self) -> Result<TimelineAuthority, TimelineError> {
        let state = (self.authority)();
        if !state.allowed || state.epochs.validate().is_err() || state.now.validate().is_err() {
            return Err(TimelineError::Unavailable);
        }
        Ok(state)
    }
    fn day(&self, date: &str, state: &TimelineAuthority) -> Result<NaiveDate, TimelineError> {
        let parsed =
            NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| TimelineError::Invalid)?;
        if parsed.format("%Y-%m-%d").to_string() != date
            || parsed.year() < 1900
            || parsed > state.now.utc.with_timezone(&self.zone).date_naive()
        {
            return Err(TimelineError::Invalid);
        }
        Ok(parsed)
    }
    fn range(&self, start: NaiveDate, end: NaiveDate) -> Result<TimeRange, TimelineError> {
        Self::range_in(self.zone, start, end)
    }
    fn range_in(zone: Tz, start: NaiveDate, end: NaiveDate) -> Result<TimeRange, TimelineError> {
        let mark = |d: NaiveDate| {
            zone
                .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
                .earliest()
                .map(|at| TimeMark {
                    utc: at.to_utc(),
                    original_timezone: zone.to_string(),
                    uncertainty_ms: 0,
                })
                .ok_or(TimelineError::Invalid)
        };
        Ok(TimeRange {
            start: mark(start)?,
            end: mark(end)?,
        })
    }
    fn record(&self, id: EntityId, state: &TimelineAuthority) -> Option<WorkTimelineItem> {
        if let Ok(event) = self.outcomes.event(id, &state.scope, &state.epochs) {
            return Some(WorkTimelineItem {
                id: event.id,
                occurred: event.occurred.clone(),
                stage: serde_json::to_value(&event.event.stage)
                    .ok()?
                    .as_str()?
                    .into(),
                extent: event.contribution.extent.clone(),
                known_at: event.known_at.clone(),
                logical_action: event.command.logical_action,
            });
        }
        self.native.as_ref()?.item(id, state).ok().flatten()
    }
    fn records(
        &self,
        range: &TimeRange,
        state: &TimelineAuthority,
    ) -> Result<(Vec<WorkTimelineItem>, u32), TimelineError> {
        let result = self
            .outcomes
            .snapshot_event_ids(&state.scope, Some(range), &state.now)
            .map_err(|_| TimelineError::Unavailable)?;
        let mut records = result
            .matched
            .iter()
            .filter_map(|p| self.record(p.id, state))
            .collect::<Vec<_>>();
        if let Some(native) = &self.native {
            records.extend(native.range(range, state)?);
        }
        let unknown = result
            .unknown_occurrence
            .iter()
            .filter(|p| self.record(p.id, state).is_some())
            .count()
            .min(u32::MAX as usize) as u32;
        Ok((records, unknown))
    }
    fn time(event: &WorkTimelineItem) -> Option<chrono::DateTime<chrono::Utc>> {
        match &event.occurred {
            OccurrenceTime::Known { at } => Some(at.utc),
            OccurrenceTime::Interval { range } => Some(range.start.utc),
            _ => None,
        }
    }
    /// Current desktop records in the paired phone's display zone. This read
    /// creates no desktop cursor and does not expose the desktop detail view.
    pub(crate) fn for_phone(
        &self,
        date: NaiveDate,
        zone: Tz,
        state: &TimelineAuthority,
    ) -> Result<Vec<WorkTimelineItem>, TimelineError> {
        if !state.allowed || date > state.now.utc.with_timezone(&zone).date_naive() {
            return Err(TimelineError::Invalid);
        }
        // A local day can start after midnight or be skipped on a timezone
        // transition. Use a UTC candidate window, then apply the exact local date.
        let begin = date.pred_opt().ok_or(TimelineError::Invalid)?;
        let end = date.checked_add_days(chrono::Days::new(2)).ok_or(TimelineError::Invalid)?;
        let range = Self::range_in(chrono_tz::UTC, begin, end)?;
        let (mut records, _) = self.records(&range, state)?;
        records.retain(|record| {
            Self::time(record).is_some_and(|at| at.with_timezone(&zone).date_naive() == date)
        });
        records.sort_by(|a, b| Self::time(b).cmp(&Self::time(a)).then(a.id.cmp(&b.id)));
        let mut actions = BTreeSet::new();
        records.retain(|record| actions.insert(record.logical_action));
        Ok(records)
    }
    pub fn page(
        &self,
        date: &str,
        cursor: Option<&str>,
    ) -> Result<WorkTimelinePage, TimelineError> {
        let state = self.current()?;
        let day = self.day(date, &state)?;
        let mut cache = self.cache.lock().map_err(|_| TimelineError::Unavailable)?;
        cache.snapshots.retain(|_, s| s.expires > state.now.utc);
        let retained = cache.snapshots.keys().copied().collect::<BTreeSet<_>>();
        cache.cursors.retain(|_, (id, _)| retained.contains(id));
        let (snapshot_id, position) = if let Some(cursor) = cursor {
            cache
                .cursors
                .get(cursor)
                .copied()
                .ok_or(TimelineError::Expired)?
        } else {
            if cache.snapshots.len() >= 64 {
                if let Some(oldest_id) = cache
                    .snapshots
                    .iter()
                    .min_by_key(|(_, s)| s.expires)
                    .map(|(id, _)| *id)
                {
                    cache.snapshots.remove(&oldest_id);
                    cache.cursors.retain(|_, (sid, _)| *sid != oldest_id);
                }
            }
            if cache.snapshots.values().map(|s| s.ids.len()).sum::<usize>() >= 200_000 {
                return Err(TimelineError::Unavailable);
            }
            let range = self.range(day, day.succ_opt().ok_or(TimelineError::Invalid)?)?;
            let (mut records, unknown) = self.records(&range, &state)?;
            records.sort_by(|a, b| Self::time(b).cmp(&Self::time(a)).then(a.id.cmp(&b.id)));
            let mut actions = BTreeSet::new();
            let ids = records
                .into_iter()
                .filter(|e| actions.insert(e.logical_action))
                .map(|e| e.id)
                .collect::<Vec<_>>();
            if ids.len() > 100_000 {
                return Err(TimelineError::Unavailable);
            }
            let id = RunId::new();
            cache.snapshots.insert(
                id,
                Snapshot {
                    date: date.into(),
                    ids,
                    logical_actions: actions,
                    scope: state.scope.clone(),
                    epochs: state.epochs.clone(),
                    watermark: state.memory_seq,
                    expires: state.now.utc + chrono::Duration::minutes(10),
                    unknown,
                },
            );
            (id, 0)
        };
        let snapshot = cache
            .snapshots
            .get(&snapshot_id)
            .ok_or(TimelineError::Expired)?;
        if snapshot.date != date || snapshot.scope != state.scope || snapshot.epochs != state.epochs
        {
            return Err(TimelineError::Expired);
        }
        let end = (position + 30).min(snapshot.ids.len());
        if position > end {
            return Err(TimelineError::Invalid);
        }
        let mut unavailable = 0;
        let items = snapshot.ids[position..end]
            .iter()
            .filter_map(|id| {
                let Some(event) = self.record(*id, &state) else {
                    unavailable += 1;
                    return None;
                };
                if Self::time(&event)
                    .is_none_or(|at| at.with_timezone(&self.zone).date_naive() != day)
                {
                    unavailable += 1;
                    return None;
                }
                Some(event)
            })
            .collect();
        let watermark = snapshot.watermark;
        let unknown = snapshot.unknown;
        let next = if end < snapshot.ids.len() {
            Some(RunId::new().to_string())
        } else {
            None
        };
        if let Some(key) = &next {
            if cache.cursors.len() >= 4096 {
                return Err(TimelineError::Unavailable);
            }
            cache.cursors.insert(key.clone(), (snapshot_id, end));
        }
        let after = self.current()?;
        if after.epochs != state.epochs || after.scope != state.scope {
            return Err(TimelineError::Expired);
        }
        Ok(WorkTimelinePage {
            date: date.into(),
            snapshot_id,
            snapshot_watermark: watermark,
            items,
            next_cursor: next,
            unavailable_count: unavailable,
            unknown_time_count: unknown,
            coverage_known: false,
        })
    }
    pub fn changes(
        &self,
        date: &str,
        snapshot_id: RunId,
    ) -> Result<TimelineChanges, TimelineError> {
        let state = self.current()?;
        let day = self.day(date, &state)?;
        let cache = self.cache.lock().map_err(|_| TimelineError::Unavailable)?;
        let snapshot = cache
            .snapshots
            .get(&snapshot_id)
            .ok_or(TimelineError::Expired)?;
        if snapshot.date != date
            || snapshot.scope != state.scope
            || snapshot.epochs != state.epochs
            || snapshot.expires <= state.now.utc
        {
            return Err(TimelineError::Expired);
        }
        let range = self.range(day, day.succ_opt().ok_or(TimelineError::Invalid)?)?;
        let (latest, _) = self.records(&range, &state)?;
        let old = snapshot.ids.iter().copied().collect::<BTreeSet<_>>();
        let mut actions = BTreeSet::new();
        let new_count = latest
            .into_iter()
            .filter(|p| !old.contains(&p.id))
            .filter(|e| !snapshot.logical_actions.contains(&e.logical_action))
            .filter(|e| actions.insert(e.logical_action))
            .count()
            .min(u32::MAX as usize) as u32;
        let unavailable_ids = snapshot
            .ids
            .iter()
            .copied()
            .filter(|id| self.record(*id, &state).is_none())
            .collect();
        let after = self.current()?;
        if after.epochs != state.epochs || after.scope != state.scope {
            return Err(TimelineError::Expired);
        }
        Ok(TimelineChanges {
            new_count,
            unavailable_ids,
        })
    }
    pub fn calendar(
        &self,
        year: i32,
        month: Option<u32>,
    ) -> Result<Vec<WorkCalendarDay>, TimelineError> {
        Ok(self.calendar_snapshot(year, month)?.days)
    }
    pub fn calendar_snapshot(
        &self,
        year: i32,
        month: Option<u32>,
    ) -> Result<WorkCalendarSnapshot, TimelineError> {
        let state = self.current()?;
        let today = state.now.utc.with_timezone(&self.zone).date_naive();
        if !(1900..=today.year()).contains(&year) || month.is_some_and(|m| !(1..=12).contains(&m)) {
            return Err(TimelineError::Invalid);
        }
        let first =
            NaiveDate::from_ymd_opt(year, month.unwrap_or(1), 1).ok_or(TimelineError::Invalid)?;
        if first > today {
            return Err(TimelineError::Invalid);
        }
        let end = if let Some(month) = month {
            if month == 12 {
                NaiveDate::from_ymd_opt(year + 1, 1, 1)
            } else {
                NaiveDate::from_ymd_opt(year, month + 1, 1)
            }
        } else {
            NaiveDate::from_ymd_opt(year + 1, 1, 1)
        }
        .ok_or(TimelineError::Invalid)?;
        let range = self.range(first, end)?;
        let (records, _) = self.records(&range, &state)?;
        let mut counts = BTreeMap::<String, BTreeSet<RunId>>::new();
        for record in records {
            if let Some(at) = Self::time(&record) {
                let d = at.with_timezone(&self.zone).date_naive();
                if d >= first && d < end && d <= today {
                    counts
                        .entry(d.to_string())
                        .or_default()
                        .insert(record.logical_action);
                }
            }
        }
        let mut days = Vec::new();
        let mut date = first;
        while date < end && date <= today {
            let key = date.to_string();
            days.push(WorkCalendarDay {
                records: counts.get(&key).map_or(0, |rows| rows.len() as u32),
                date: key,
                coverage_known: false,
            });
            date = date.succ_opt().ok_or(TimelineError::Invalid)?;
        }
        let after = self.current()?;
        if after.epochs != state.epochs || after.scope != state.scope {
            return Err(TimelineError::Expired);
        }
        Ok(WorkCalendarSnapshot {
            days,
            watermark: state.memory_seq,
        })
    }
}
