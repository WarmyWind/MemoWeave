//! Bounded catalog of currently readable long-term text. No private-table query
//! is required in RET/OPS; metadata and R1 are not promoted into content grants.
use super::*;
use chrono::Days;
use memoweave_domain::calendar::{mentions::DayWindow, occurrence_day};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextCatalog {
    pub references: Vec<EvidenceRef>,
    pub sources: u32,
    pub pending_sources: u32,
    pub partial_sources: u32,
    pub text_bytes: u64,
    pub complete: bool,
    pub manifest_sha256: String,
}
/// Trusted lifecycle metadata, including hidden/expired sources. This port
/// never resolves text or opens blobs, and grants no content access.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifecycleSourceMetadata {
    pub source: SourceRef,
    pub revision: RevisionRef,
    pub use_scope: UseScope,
    pub canonical_group: String,
    pub kind: SourceKind,
    pub recorded_at: TimeMark,
    pub lifecycle: SourceLifecycle,
}
impl SourceStore {
    /// Date seeds for ordinary text recall, from the existing occurrence
    /// index. Compare civil days in each source's original timezone.
    pub fn occurrence_candidates(
        &self,
        window: DayWindow,
        limit: u32,
    ) -> Result<(Vec<SourceRef>, bool), IngestionError> {
        if !(0..=30).contains(&(window.end - window.start).num_days()) || !(1..=128).contains(&limit) {
            return Err(IngestionError::Invalid);
        }
        let bound = |day: chrono::NaiveDate| day.and_hms_opt(0, 0, 0).map(|at| at.and_utc().timestamp_millis());
        // UTC bounds cover civil-date offsets on either side of midnight.
        let start = window.start.checked_sub_days(Days::new(1)).and_then(bound).ok_or(IngestionError::Invalid)?;
        let end = window.end.checked_add_days(Days::new(2)).and_then(bound).ok_or(IngestionError::Invalid)?;
        let rows = self.reader.query(|db| db.query_map(
            "SELECT current_json FROM ing_sources WHERE occurred_ms>=?1 AND occurred_ms<?2
             ORDER BY occurred_ms,source_key LIMIT 513",
            rusqlite::params![start, end], |row| row.get::<_, String>(0),
        )).map_err(persist)?;
        let mut partial = rows.len() > 512;
        let mut sources = Vec::new();
        for raw in rows.into_iter().take(512) {
            let stored: SourceRecord = serde_json::from_str(&raw).map_err(persist)?;
            if !occurrence_day(&stored.time.occurred).is_some_and(|day| window.overlaps(DayWindow::day(day))) {
                continue;
            }
            let current = match self.current(&stored.source, &UseScope::LongTerm) {
                Ok(current) if current.revision == stored.revision => current,
                Ok(_) | Err(IngestionError::Unavailable(_)) => continue,
                Err(error) => return Err(error),
            };
            if !occurrence_day(&current.time.occurred).is_some_and(|day| window.overlaps(DayWindow::day(day))) {
                continue;
            }
            if sources.len() == limit as usize {
                partial = true;
                break;
            }
            sources.push(current.source);
        }
        Ok((sources, partial))
    }

    /// Return currently readable microphone sources from other devices by
    /// occurrence time. Import/receipt time cannot select a candidate.
    pub fn neighboring_microphone_captures(
        &self,
        source: &SourceRef,
        earliest_ms: i64,
        latest_ms: i64,
    ) -> Result<Vec<SourceRecord>, IngestionError> {
        if earliest_ms > latest_ms || latest_ms.saturating_sub(earliest_ms) > 120_000 {
            return Err(IngestionError::Invalid);
        }
        let device = source.device_id.to_string();
        let records = self
            .reader
            .query(|conn| {
                conn.query_map(
                    "SELECT current_json FROM ing_sources WHERE occurred_ms BETWEEN ?1 AND ?2
                      AND json_extract(current_json,'$.kind')='microphone'
                      AND json_extract(current_json,'$.source.device_id')<>?3
                      AND COALESCE(json_extract(current_json,'$.lifecycle'),'active')='active'
                      ORDER BY occurred_ms,source_key LIMIT 129",
                    rusqlite::params![earliest_ms, latest_ms, device],
                    |row| row.get::<_, String>(0),
                )
            })
            .map_err(persist)?;
        if records.len() > 128 {
            return Err(IngestionError::Invalid);
        }
        let mut current = Vec::new();
        for raw in records {
            let stored: SourceRecord = serde_json::from_str(&raw).map_err(persist)?;
            match self.current(&stored.source, &UseScope::LongTerm) {
                Ok(record) if record.revision == stored.revision => current.push(record),
                Ok(_) | Err(IngestionError::Unavailable(_)) => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(current)
    }

    pub fn lifecycle_catalog(
        &self,
        max_sources: u32,
    ) -> Result<Vec<LifecycleSourceMetadata>, IngestionError> {
        if max_sources == 0 || max_sources > 100000 {
            return Err(IngestionError::Invalid);
        }
        let rows=self.reader.query(|c|c.query_map("SELECT source_key,current_json,canonical_group FROM ing_sources ORDER BY source_key LIMIT ?1",[i64::from(max_sources)+1],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))).map_err(persist)?;
        if rows.len() > max_sources as usize {
            return Err(IngestionError::Invalid);
        }
        let mut result = Vec::new();
        for (key, raw, group) in rows {
            let record: SourceRecord = serde_json::from_str(&raw).map_err(persist)?;
            if record.source.idempotency_key() != key
                || record.use_scope != UseScope::LongTerm
                || group.is_empty()
            {
                return Err(IngestionError::Invalid);
            }
            result.push(LifecycleSourceMetadata {
                source: record.source,
                revision: record.revision,
                use_scope: record.use_scope,
                canonical_group: group,
                kind: record.kind,
                recorded_at: record.time.recorded_at,
                lifecycle: record.lifecycle,
            });
        }
        Ok(result)
    }
    pub fn long_term_text_catalog(
        &self,
        max_sources: u32,
        max_units: u32,
        max_bytes: u64,
        live: impl Fn() -> bool,
    ) -> Result<TextCatalog, IngestionError> {
        if max_sources == 0
            || max_sources > 1_000_000
            || max_units == 0
            || max_units > 100000
            || max_bytes == 0
            || max_bytes > 256 << 20
        {
            return Err(IngestionError::Invalid);
        }
        if !live() {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let mut output = TextCatalog {
            references: vec![],
            sources: 0,
            pending_sources: 0,
            partial_sources: 0,
            text_bytes: 0,
            complete: true,
            manifest_sha256: String::new(),
        };
        let mut cursor = String::new();
        'pages: loop {
            let rows=self.reader.query(|c|c.query_map("SELECT source_key,current_json FROM ing_sources WHERE source_key>?1 ORDER BY source_key LIMIT 256",[&cursor],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))).map_err(persist)?;
            if rows.is_empty() {
                break;
            }
            for (key, raw) in rows {
                if !live() {
                    return Err(IngestionError::Unavailable(
                        UnavailableReason::PermissionDenied,
                    ));
                }
                cursor = key;
                let stored: SourceRecord = serde_json::from_str(&raw).map_err(persist)?;
                if stored.source.idempotency_key() != cursor {
                    return Err(IngestionError::Invalid);
                }
                if stored.use_scope != UseScope::LongTerm {
                    continue;
                }
                let source = match self.current(&stored.source, &UseScope::LongTerm) {
                    Ok(s) => s,
                    Err(IngestionError::Unavailable(_)) => continue,
                    Err(e) => return Err(e),
                };
                let view = match self.view(&source.source, &UseScope::LongTerm) {
                    Ok(v) => v,
                    Err(IngestionError::Unavailable(_)) => {
                        output.pending_sources = output.pending_sources.saturating_add(1);
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                if view.revision != source.revision {
                    return Err(IngestionError::Conflict);
                }
                let units = if matches!(source.kind, SourceKind::ImportedImage | SourceKind::Screen)
                {
                    match crate::import_media::image_text_projection(&view)
                        .map_err(|_| IngestionError::Invalid)?
                    {
                        Some(full) => vec![full],
                        None => view
                            .units
                            .iter()
                            .filter(|u| !u.text.trim().is_empty())
                            .collect(),
                    }
                } else {
                    view.units
                        .iter()
                        .filter(|u| !u.text.trim().is_empty())
                        .collect::<Vec<_>>()
                };
                if units.is_empty() {
                    output.pending_sources = output.pending_sources.saturating_add(1);
                    continue;
                }
                let bytes = units.iter().map(|u| u.text.len() as u64).sum::<u64>();
                if output.sources >= max_sources
                    || output.references.len() + units.len() > max_units as usize
                    || output.text_bytes.saturating_add(bytes) > max_bytes
                {
                    output.complete = false;
                    break 'pages;
                }
                output.sources += 1;
                output.partial_sources += u32::from(!view.gaps.is_empty());
                output.text_bytes += bytes;
                for unit in units {
                    output.references.push(EvidenceRef {
                        source: source.source.clone(),
                        source_revision: source.revision.clone(),
                        locator: EvidenceLocator::Text {
                            unit: unit.unit.clone(),
                            start_char: 0,
                            end_char: unit
                                .text
                                .chars()
                                .count()
                                .try_into()
                                .map_err(|_| IngestionError::Invalid)?,
                        },
                    });
                }
            }
        }
        if !live() {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        output.manifest_sha256 = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&output.references).map_err(|_| IngestionError::Invalid)?
            )
        );
        Ok(output)
    }

    /// Search active long-term sources whose `display_name` (folder path or file name)
    /// matches informative query terms, returning `(SourceRef, matched_term_count)`.
    pub fn display_name_candidates(
        &self,
        terms: &[String],
        limit: u32,
    ) -> Result<Vec<(SourceRef, u32)>, IngestionError> {
        if terms.is_empty() || limit == 0 || limit > 128 {
            return Ok(vec![]);
        }
        let needles: Vec<String> = terms
            .iter()
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        if needles.is_empty() {
            return Ok(vec![]);
        }
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT current_json FROM ing_sources
                     WHERE COALESCE(json_extract(current_json,'$.lifecycle'),'active')='active'
                     ORDER BY recorded_ms DESC, source_key
                     LIMIT 1024",
                    [],
                    |row| row.get::<_, String>(0),
                )
            })
            .map_err(persist)?;
        let mut matched: Vec<(SourceRef, u32, i64)> = Vec::new();
        for raw in rows {
            let stored: SourceRecord = serde_json::from_str(&raw).map_err(persist)?;
            if stored.use_scope != UseScope::LongTerm {
                continue;
            }
            let name = stored.display_name.to_lowercase();
            let count = needles
                .iter()
                .filter(|term| name.contains(term.as_str()))
                .count() as u32;
            if count == 0 {
                continue;
            }
            let current = match self.current(&stored.source, &UseScope::LongTerm) {
                Ok(current) if current.revision == stored.revision => current,
                Ok(_) | Err(IngestionError::Unavailable(_)) => continue,
                Err(error) => return Err(error),
            };
            let recorded_ms = current.time.recorded_at.utc.timestamp_millis();
            matched.push((current.source, count, recorded_ms));
        }
        matched.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
        matched.truncate(limit as usize);
        Ok(matched.into_iter().map(|(s, c, _)| (s, c)).collect())
    }
}
