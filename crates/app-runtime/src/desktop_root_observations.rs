//! Read-only current UND episodes; observed material is not a business outcome.
use super::*;
pub(super) fn descriptive_observation_label(
    sources: &SourceStore,
    observations: &[EvidenceRef],
    fallback: &str,
) -> String {
    let truncate = |s: &str, max: usize| {
        let t = s.trim();
        if t.chars().count() <= max {
            t.to_owned()
        } else {
            format!("{}…", t.chars().take(max.saturating_sub(1)).collect::<String>())
        }
    };
    let Some(first_ref) = observations.first() else {
        return fallback.into();
    };
    let Ok(record) = sources.current(&first_ref.source, &UseScope::LongTerm) else {
        return fallback.into();
    };
    let is_audio = matches!(
        record.kind,
        SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
    );
    if is_audio {
        for r in observations.iter().take(4) {
            if let Ok(resolved) = sources.resolve(r, &UseScope::LongTerm)
                && let Some(txt) = resolved.exact_text
            {
                let clean = txt.split_whitespace().collect::<Vec<_>>().join(" ");
                if !clean.is_empty() {
                    return format!("语音 · {}", truncate(&clean, 24));
                }
            }
        }
    }
    let cleaned = record
        .display_name
        .trim()
        .strip_suffix(" · 可见窗口")
        .or_else(|| record.display_name.trim().strip_suffix(" · 音频片段"))
        .unwrap_or(record.display_name.trim())
        .trim();
    if !cleaned.is_empty() {
        return truncate(cleaned, 30);
    }
    if record.kind == SourceKind::Screen {
        "窗口文字记录".into()
    } else {
        fallback.into()
    }
}

fn label(time: &OccurrenceTime) -> String {
    match time {
        OccurrenceTime::Known { at } => at
            .utc
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        OccurrenceTime::Interval { range } => format!(
            "{}–{}",
            range
                .start
                .utc
                .with_timezone(&chrono_tz::Asia::Shanghai)
                .format("%Y-%m-%d %H:%M"),
            range
                .end
                .utc
                .with_timezone(&chrono_tz::Asia::Shanghai)
                .format("%H:%M")
        ),
        OccurrenceTime::Unknown { .. } => "原始时间未知".into(),
    }
}
fn format_shanghai_mtime(mark: &TimeMark) -> Option<String> {
    if mark.utc.timestamp_millis() < crate::folder_organizer::MIN_VALID_WORK_MS {
        return None;
    }
    Some(format!(
        "{}（文件修改时间）",
        mark.utc
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y-%m-%d %H:%M")
    ))
}

pub(super) fn source_time_label(
    sources: &SourceStore,
    time: &OccurrenceTime,
    source: &SourceRef,
) -> String {
    match time {
        OccurrenceTime::Unknown { .. } => sources
            .imported_modified_at(source)
            .and_then(|m| format_shanghai_mtime(&m))
            .unwrap_or_else(|| "原始时间未知".into()),
        other => label(other),
    }
}

pub(super) fn observation_time_label(
    sources: &SourceStore,
    time: &OccurrenceTime,
    observations: &[EvidenceRef],
) -> String {
    if !matches!(time, OccurrenceTime::Unknown { .. }) {
        return label(time);
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut best_mtime: Option<TimeMark> = None;
    for obs in observations.iter().take(64) {
        if !seen.insert(obs.source.idempotency_key()) {
            continue;
        }
        if let Some(m) = sources.imported_modified_at(&obs.source)
            && m.utc.timestamp_millis() >= crate::folder_organizer::MIN_VALID_WORK_MS
            && best_mtime.as_ref().is_none_or(|cur| m.utc > cur.utc)
        {
            best_mtime = Some(m);
        }
    }
    best_mtime
        .as_ref()
        .and_then(format_shanghai_mtime)
        .unwrap_or_else(|| "原始时间未知".into())
}

pub(super) fn effective_occurred_ms(
    sources: &SourceStore,
    time: &OccurrenceTime,
    observations: &[EvidenceRef],
) -> i64 {
    match time {
        OccurrenceTime::Known { at } => return at.utc.timestamp_millis(),
        OccurrenceTime::Interval { range } => return range.start.utc.timestamp_millis(),
        OccurrenceTime::Unknown { .. } => {}
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut best_mtime: Option<i64> = None;
    let mut best_captured: Option<i64> = None;
    for obs in observations.iter().take(64) {
        if !seen.insert(obs.source.idempotency_key()) {
            continue;
        }
        if let Some(m) = sources.imported_modified_at(&obs.source) {
            let ms = m.utc.timestamp_millis();
            if ms >= crate::folder_organizer::MIN_VALID_WORK_MS
                && best_mtime.is_none_or(|cur| ms > cur)
            {
                best_mtime = Some(ms);
            }
        }
        if let Ok(rec) = sources.current(&obs.source, &UseScope::LongTerm) {
            let cap_ms = rec.time.captured_at.utc.timestamp_millis();
            if best_captured.is_none_or(|cur| cap_ms > cur) {
                best_captured = Some(cap_ms);
            }
        }
    }
    best_mtime.or(best_captured).unwrap_or(0)
}

impl DesktopRoot {
    pub(super) fn list_observations(
        &self,
        after: Option<EntityId>,
    ) -> Result<DesktopView, UiError> {
        const PAGE_SIZE: usize = 24;
        const MAX_SCAN_PAGES: usize = 10;
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(unavailable());
        }
        let mut collected = Vec::new();
        let mut cursor = None;
        for _ in 0..MAX_SCAN_PAGES {
            let page = self
                .modules
                .episodes
                .long_term_page(cursor, 100)
                .map_err(|_| unavailable())?;
            collected.extend(page.items);
            match page.next {
                Some(next_id) => cursor = Some(next_id),
                None => break,
            }
        }
        let mut scored: Vec<(i64, memoweave_understanding::episodes::EpisodeView)> = collected
            .into_iter()
            .map(|item| {
                let ts = effective_occurred_ms(
                    &self.modules.sources,
                    &item.record.episode.occurred,
                    &item.record.episode.observations,
                );
                (ts, item)
            })
            .collect();
        scored.sort_by(|(ts_a, a), (ts_b, b)| {
            ts_b.cmp(ts_a)
                .then_with(|| a.record.episode.id.cmp(&b.record.episode.id))
        });
        let start_idx = match after {
            Some(after_id) => match scored.iter().position(|(_, item)| item.record.episode.id == after_id) {
                Some(pos) => pos + 1,
                None => scored.len(),
            },
            None => 0,
        };
        let remaining = scored.len().saturating_sub(start_idx);
        let has_more = remaining > PAGE_SIZE;
        let mut items = Vec::with_capacity(remaining.min(PAGE_SIZE));
        for (_, item) in scored.into_iter().skip(start_idx).take(PAGE_SIZE) {
            let obs_label = descriptive_observation_label(
                &self.modules.sources,
                &item.record.episode.observations,
                "原话记录",
            );
            items.push(WorkObservationItem {
                id: item.record.episode.id,
                label: obs_label,
                time_label: observation_time_label(
                    &self.modules.sources,
                    &item.record.episode.occurred,
                    &item.record.episode.observations,
                ),
                units: item.record.episode.observations.len() as u32,
            });
        }
        let next = if has_more {
            items.last().map(|i| i.id)
        } else {
            None
        };
        if !self.profile.policy().cache_is_current(&stamp)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(unavailable());
        }
        Ok(DesktopView::WorkObservations { items, next })
    }
    pub(super) fn read_observation(&self, id: EntityId) -> Result<DesktopView, UiError> {
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(unavailable());
        }
        let view = self
            .modules
            .episodes
            .episode(id, &UseScope::LongTerm)
            .map_err(|_| unavailable())?;
        let mut units = vec![];
        let mut truncated = false;
        let mut budget = 64usize << 10;
        for reference in &view.record.episode.observations {
            if units.len() >= 64 || budget == 0 {
                truncated = true;
                break;
            }
            let resolved = self
                .modules
                .sources
                .resolve(reference, &UseScope::LongTerm)
                .map_err(|_| unavailable())?;
            let source = self
                .modules
                .sources
                .current(&reference.source, &UseScope::LongTerm)
                .map_err(|_| unavailable())?;
            let full = resolved.exact_text.ok_or_else(unavailable)?;
            let text = full.chars().take(2000.min(budget / 4)).collect::<String>();
            truncated |= text.len() != full.len();
            budget = budget.saturating_sub(text.len());
            units.push(WorkObservationUnit {
                source: reference.source.clone(),
                revision: reference.source_revision.clone(),
                label: source.display_name,
                time_label: source_time_label(
                    &self.modules.sources,
                    &resolved.time.occurred,
                    &reference.source,
                ),
                text,
                original_available: source.availability.raw == Availability::Available,
            });
        }
        if !self.profile.policy().cache_is_current(&stamp)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(unavailable());
        }
        Ok(DesktopView::WorkObservationDetail {
            episode: id,
            units,
            truncated,
        })
    }
}
