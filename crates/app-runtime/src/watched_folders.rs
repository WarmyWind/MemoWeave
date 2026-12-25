//! Opt-In Watched Project Folders Incremental Sync Engine (strictly READ-ONLY on user disk).
use crate::{
    desktop_imports::DesktopImports,
    desktop_root::DesktopRoot,
    folder_organizer::{
        DEFAULT_LARGE_FILE_THRESHOLD_MB, HISTORICAL_AGE_MS, ScannedFileRecord,
        analyze_folder_readonly, build_folder_edge, compute_group_temporal_stats,
        effective_file_work_ms, format_size_mb, importance_label_zh, is_native_batch_ext,
        merge_idempotent_node, shanghai_ymd_hm, short_hash,
    },
    kb_store::{
        ActiveKbNodeLookup, KbStore, StoredKbEdge, StoredKbNode, StoredTimelineEntry, now_ms,
    },
    native_batch::{
        BatchStaging, FrozenBatch, clean_display_path, validate_local_directory, verbatim_fs_path,
    },
    profile::LocalProfile,
};
use memoweave_desktop::{
    DesktopView, ImportUse, UiError, WatchedFolderItem, WatchedFolderScanSummary, error,
};
use memoweave_domain::{EntityId, RunId};
use memoweave_policy::Stage;
use memoweave_storage::{rusqlite, zip_extract};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::Read as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::UNIX_EPOCH,
};

const WATCHED_PARSE_MAX_FILES: usize = 64;
const WATCHED_PARSE_MAX_BYTES: u64 = 64 * 1024 * 1024;
const WATCHED_PER_FILE_MAX_BYTES: u64 = 32 * 1024 * 1024;
/// Editor save-storm window: >= 3 distinct saves of the same file within 10s engages
/// burst coalescing so 100 rapid Ctrl+S / auto-saves collapse into 1 settled parse.
const SAVE_STORM_WINDOW_MS: i64 = 10_000;
const SAVE_STORM_TRIGGER_COUNT: usize = 3;
const SAVE_STORM_COOLDOWN_MS: i64 = 15_000;
/// Transient lock failures walk the full exponential backoff ladder
/// (`0s -> 15s -> 45s -> 180s -> 600s`, ~14 min total) before quarantining that exact
/// `(size_bytes, mtime_ms)` fingerprint on failure #6; deterministic invalid/corrupt
/// files quarantine immediately and auto-clear as soon as the user fixes/saves the file.
const TRANSIENT_LOCK_BACKOFF_MS: &[i64] = &[0, 15_000, 45_000, 180_000, 600_000];
const MAX_CONSECUTIVE_FILE_FAILURES: u32 = TRANSIENT_LOCK_BACKOFF_MS.len() as u32 + 1;
const MAX_RESILIENCE_FOLDERS: usize = 64;
const MAX_RESILIENCE_FILES_PER_FOLDER: usize = 4_096;
const DIFF_TEXT_MAX_BYTES: usize = 256 * 1024;
const DIFF_DOCX_MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const DIFF_DOCX_XML_MAX_BYTES: usize = 1024 * 1024;
const DIFF_PDF_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const DIFF_PDF_READ_MAX_BYTES: usize = 2 * 1024 * 1024;
const DIFF_PDF_STREAM_INFLATE_MAX_BYTES: usize = 256 * 1024;
const DIFF_PDF_TOTAL_TEXT_MAX_BYTES: usize = 512 * 1024;
const DIFF_MAX_BASELINE_LINES: usize = 256;
const DIFF_MAX_LINE_CHARS: usize = 100;
const DIFF_MAX_FILES_PER_SCAN: usize = 64;
const DIFF_MAX_SEED_ON_ADD: usize = 256;
const TIMELINE_BODY_MAX_CHARS: usize = 1_800;

#[derive(Debug, Default, Clone)]
struct FileResilienceEntry {
    recent_mod_times: VecDeque<i64>,
    save_storm_until_ms: i64,
    last_seen_fingerprint: Option<(u64, i64)>,
    failure_count: u32,
    failed_fingerprint: Option<(u64, i64)>,
    backoff_until_ms: i64,
    quarantined: bool,
    last_error_code: Option<String>,
    baseline_lines: Option<Vec<String>>,
    baseline_size_bytes: Option<u64>,
}

#[derive(Debug, Default)]
struct FolderResilienceState {
    files: BTreeMap<String, FileResilienceEntry>,
}

#[derive(Debug, Default)]
struct WatchedFolderResilienceStore {
    folders: BTreeMap<String, FolderResilienceState>,
}

impl WatchedFolderResilienceStore {
    fn folder_mut(&mut self, folder_id: &str) -> &mut FolderResilienceState {
        if !self.folders.contains_key(folder_id) && self.folders.len() >= MAX_RESILIENCE_FOLDERS {
            if let Some(oldest) = self.folders.keys().next().cloned() {
                self.folders.remove(&oldest);
            }
        }
        self.folders.entry(folder_id.to_owned()).or_default()
    }

    fn remove_folder(&mut self, folder_id: &str) {
        self.folders.remove(folder_id);
    }

    fn clear_removed_files(&mut self, folder_id: &str, removed: &[String]) {
        if let Some(folder) = self.folders.get_mut(folder_id) {
            for rel in removed {
                folder.files.remove(rel);
            }
        }
    }

    /// Evaluates save-storm bursts, quarantine state, and lock-backoff priority for a
    /// changed file before enqueueing auto-parse. Auto-clears failure/quarantine state
    /// the instant `(size_bytes, mtime_ms)` changes (user repaired/re-saved the file).
    fn classify_candidate(
        &mut self,
        folder_id: &str,
        rel_path: &str,
        fingerprint: (u64, i64),
        is_modification: bool,
        now_ms: i64,
    ) -> CandidateDisposition {
        let folder = self.folder_mut(folder_id);
        if !folder.files.contains_key(rel_path) && folder.files.len() >= MAX_RESILIENCE_FILES_PER_FOLDER {
            if let Some(oldest) = folder.files.keys().next().cloned() {
                folder.files.remove(&oldest);
            }
        }
        let entry = folder.files.entry(rel_path.to_owned()).or_default();

        // File content/mtime changed since last failure -> clear prior failure/quarantine!
        if entry.failed_fingerprint.is_some_and(|fp| fp != fingerprint) {
            entry.failure_count = 0;
            entry.failed_fingerprint = None;
            entry.backoff_until_ms = 0;
            entry.quarantined = false;
            entry.last_error_code = None;
        }

        if entry.quarantined {
            return CandidateDisposition::Quarantined;
        }

        // Save-storm detection: record distinct modification fingerprints in sliding 10s window.
        let fp_changed = entry.last_seen_fingerprint != Some(fingerprint);
        entry.last_seen_fingerprint = Some(fingerprint);
        if is_modification && fp_changed {
            while let Some(&front) = entry.recent_mod_times.front() {
                if now_ms.saturating_sub(front) > SAVE_STORM_WINDOW_MS {
                    entry.recent_mod_times.pop_front();
                } else {
                    break;
                }
            }
            while entry.recent_mod_times.len() >= 16 {
                entry.recent_mod_times.pop_front();
            }
            entry.recent_mod_times.push_back(now_ms);
            if entry.recent_mod_times.len() >= SAVE_STORM_TRIGGER_COUNT {
                entry.save_storm_until_ms = now_ms.saturating_add(SAVE_STORM_COOLDOWN_MS);
            }
        }

        if entry.save_storm_until_ms > now_ms {
            return CandidateDisposition::SaveStormCoalesced;
        }

        if entry.backoff_until_ms > now_ms {
            return CandidateDisposition::BackedOff;
        }

        if entry.failure_count > 0 {
            CandidateDisposition::RetryDeprioritized
        } else {
            CandidateDisposition::ReadyFresh
        }
    }

    fn record_accepted(&mut self, folder_id: &str, rel_path: &str, fingerprint: (u64, i64)) {
        let folder = self.folder_mut(folder_id);
        let entry = folder.files.entry(rel_path.to_owned()).or_default();
        entry.last_seen_fingerprint = Some(fingerprint);
        entry.save_storm_until_ms = 0;
        entry.failure_count = 0;
        entry.failed_fingerprint = None;
        entry.backoff_until_ms = 0;
        entry.quarantined = false;
        entry.last_error_code = None;
    }

    /// Records a per-file freeze/validation failure. Returns `true` iff the file crossed
    /// into deterministic quarantine for `(size_bytes, mtime_ms)` so the caller commits its
    /// tracking baseline and stops looping infinitely.
    fn record_failure(
        &mut self,
        folder_id: &str,
        rel_path: &str,
        fingerprint: (u64, i64),
        error_code: &str,
        now_ms: i64,
    ) -> bool {
        let folder = self.folder_mut(folder_id);
        let entry = folder.files.entry(rel_path.to_owned()).or_default();
        if entry.failed_fingerprint != Some(fingerprint) {
            entry.failure_count = 0;
            entry.failed_fingerprint = Some(fingerprint);
        }
        entry.failure_count = entry.failure_count.saturating_add(1);
        entry.last_error_code = Some(error_code.to_owned());

        let deterministic = matches!(
            error_code,
            "import_selection_invalid"
                | "import_unsafe_content"
                | "import_binary_text"
                | "import_size_limit"
        );
        if deterministic || entry.failure_count >= MAX_CONSECUTIVE_FILE_FAILURES {
            entry.quarantined = true;
            entry.backoff_until_ms = 0;
            return true;
        }

        let idx = (entry.failure_count.saturating_sub(1) as usize)
            .min(TRANSIENT_LOCK_BACKOFF_MS.len() - 1);
        let delay = TRANSIENT_LOCK_BACKOFF_MS[idx];
        entry.backoff_until_ms = if delay > 0 {
            now_ms.saturating_add(delay)
        } else {
            0
        };
        false
    }

    fn seed_baseline(
        &mut self,
        folder_id: &str,
        rel_path: &str,
        lines: Option<Vec<String>>,
        size_bytes: u64,
    ) {
        let folder = self.folder_mut(folder_id);
        if !folder.files.contains_key(rel_path)
            && folder.files.len() >= MAX_RESILIENCE_FILES_PER_FOLDER
        {
            if let Some(oldest) = folder.files.keys().next().cloned() {
                folder.files.remove(&oldest);
            }
        }
        let entry = folder.files.entry(rel_path.to_owned()).or_default();
        entry.baseline_lines = lines;
        entry.baseline_size_bytes = Some(size_bytes);
    }

    fn get_baseline(&self, folder_id: &str, rel_path: &str) -> (Option<Vec<String>>, Option<u64>) {
        self.folders
            .get(folder_id)
            .and_then(|folder| folder.files.get(rel_path))
            .map(|entry| (entry.baseline_lines.clone(), entry.baseline_size_bytes))
            .unwrap_or((None, None))
    }
}

fn is_diffable_doc_ext(ext: &str) -> bool {
    matches!(ext, "md" | "markdown" | "txt" | "docx" | "pdf")
}

fn open_file_readonly_shared(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(0x0000_0001 | 0x0000_0002 | 0x0000_0004);
    }
    opts.open(verbatim_fs_path(path))
}

fn read_prefix_readonly(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    let file = open_file_readonly_shared(path).ok()?;
    let mut out = Vec::with_capacity(max_bytes.min(32 * 1024));
    file.take(max_bytes as u64).read_to_end(&mut out).ok()?;
    Some(out)
}

fn truncate_chars_ellipsis(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn is_clean_printable_line(line: &str) -> bool {
    let mut total = 0usize;
    let mut meaningful = 0usize;
    let mut printable = 0usize;
    for ch in line.chars() {
        total += 1;
        if ch.is_control() {
            continue;
        }
        printable += 1;
        if ch.is_alphanumeric() || ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
            meaningful += 1;
        }
    }
    total >= 2 && meaningful >= 2 && printable * 10 >= total * 8
}

fn normalize_diff_lines(text: &str) -> Vec<String> {
    let cleaned = text.trim_start_matches('\u{FEFF}');
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw_line in cleaned.lines() {
        let collapsed: String = raw_line.split_whitespace().collect::<Vec<_>>().join(" ");
        let trimmed = collapsed.trim();
        if trimmed.is_empty() || !is_clean_printable_line(trimmed) {
            continue;
        }
        let clipped = truncate_chars_ellipsis(trimmed, DIFF_MAX_LINE_CHARS);
        if seen.insert(clipped.clone()) {
            out.push(clipped);
            if out.len() >= DIFF_MAX_BASELINE_LINES {
                break;
            }
        }
    }
    out
}

fn decode_xml_entities_basic(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';')
            && semi <= 12
        {
            let ent = &after[..semi];
            let decoded = match ent {
                "amp" => Some("&".to_owned()),
                "lt" => Some("<".to_owned()),
                "gt" => Some(">".to_owned()),
                "quot" => Some("\"".to_owned()),
                "apos" => Some("'".to_owned()),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                }
                _ if ent.starts_with('#') => ent[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(s) = decoded {
                out.push_str(&s);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn extract_docx_xml_text(xml_bytes: &[u8]) -> String {
    let xml = String::from_utf8_lossy(xml_bytes);
    let mut out = String::with_capacity(xml.len().min(64 * 1024));
    let mut in_tag = false;
    let mut tag_buf = String::new();
    let mut text_chunk = String::new();
    for ch in xml.chars() {
        if in_tag {
            if ch == '>' {
                in_tag = false;
                let tag = tag_buf.trim();
                let lower = tag.to_ascii_lowercase();
                if lower.starts_with("/w:p")
                    || lower.starts_with("w:br")
                    || lower.starts_with("w:cr")
                    || lower.starts_with("/w:tr")
                {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                } else if lower.starts_with("w:tab") || lower.starts_with("/w:tc") {
                    out.push(' ');
                }
                tag_buf.clear();
            } else if tag_buf.len() < 32 {
                tag_buf.push(ch);
            }
        } else if ch == '<' {
            if !text_chunk.is_empty() {
                out.push_str(&decode_xml_entities_basic(&text_chunk));
                text_chunk.clear();
            }
            in_tag = true;
            tag_buf.clear();
        } else {
            text_chunk.push(ch);
        }
    }
    if !text_chunk.is_empty() {
        out.push_str(&decode_xml_entities_basic(&text_chunk));
    }
    out
}

fn decode_pdf_bytes_text(raw: &[u8]) -> String {
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let mut units = Vec::with_capacity((raw.len() - 2) / 2);
        for pair in raw[2..].chunks_exact(2) {
            units.push(u16::from_be_bytes([pair[0], pair[1]]));
        }
        return String::from_utf16_lossy(&units);
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_owned();
    }
    raw.iter()
        .map(|&b| if (0x20..=0x7E).contains(&b) { b as char } else { ' ' })
        .collect()
}

fn parse_pdf_literal_string(data: &[u8], start_after_open: usize) -> (String, usize) {
    let mut out = Vec::new();
    let mut i = start_after_open;
    let mut depth = 1usize;
    while i < data.len() && depth > 0 {
        let b = data[i];
        i += 1;
        match b {
            b'\\' if i < data.len() => {
                let esc = data[i];
                i += 1;
                match esc {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' | b'f' => out.push(b' '),
                    b'(' | b')' | b'\\' => out.push(esc),
                    b'\r' => {
                        if i < data.len() && data[i] == b'\n' {
                            i += 1;
                        }
                    }
                    b'\n' => {}
                    b'0'..=b'7' => {
                        let mut val = (esc - b'0') as u32;
                        for _ in 0..2 {
                            if i < data.len() && (b'0'..=b'7').contains(&data[i]) {
                                val = (val << 3) | ((data[i] - b'0') as u32);
                                i += 1;
                            } else {
                                break;
                            }
                        }
                        out.push((val & 0xFF) as u8);
                    }
                    other => out.push(other),
                }
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
            }
            b')' => {
                depth -= 1;
                if depth > 0 {
                    out.push(b')');
                }
            }
            other => out.push(other),
        }
    }
    (decode_pdf_bytes_text(&out), i)
}

fn parse_pdf_hex_string(data: &[u8], start_after_lt: usize) -> (String, usize) {
    let mut hex = Vec::new();
    let mut i = start_after_lt;
    while i < data.len() {
        let b = data[i];
        i += 1;
        if b == b'>' {
            break;
        }
        if b.is_ascii_hexdigit() {
            hex.push(b);
        }
    }
    if hex.len() % 2 == 1 {
        hex.push(b'0');
    }
    let mut raw = Vec::with_capacity(hex.len() / 2);
    for pair in hex.chunks_exact(2) {
        let s = [pair[0], pair[1]];
        if let Ok(text) = std::str::from_utf8(&s)
            && let Ok(val) = u8::from_str_radix(text, 16)
        {
            raw.push(val);
        }
    }
    (decode_pdf_bytes_text(&raw), i)
}

fn parse_pdf_content_stream_text(stream: &[u8], out: &mut String, cap: usize) {
    let mut i = 0usize;
    let mut in_text = false;
    while i < stream.len() && out.len() < cap {
        let b = stream[i];
        if b == b'B'
            && i + 1 < stream.len()
            && stream[i + 1] == b'T'
            && (i == 0 || stream[i - 1].is_ascii_whitespace())
            && (i + 2 == stream.len() || stream[i + 2].is_ascii_whitespace())
        {
            in_text = true;
            i += 2;
            continue;
        }
        if b == b'E'
            && i + 1 < stream.len()
            && stream[i + 1] == b'T'
            && (i == 0 || stream[i - 1].is_ascii_whitespace())
            && (i + 2 == stream.len() || stream[i + 2].is_ascii_whitespace())
        {
            if in_text && !out.ends_with('\n') {
                out.push('\n');
            }
            in_text = false;
            i += 2;
            continue;
        }
        if in_text {
            if b == b'(' {
                let (s, next) = parse_pdf_literal_string(stream, i + 1);
                out.push_str(&s);
                i = next;
                continue;
            }
            if b == b'<' && i + 1 < stream.len() && stream[i + 1] != b'<' {
                let (s, next) = parse_pdf_hex_string(stream, i + 1);
                out.push_str(&s);
                i = next;
                continue;
            }
            if b == b'T'
                && i + 1 < stream.len()
                && matches!(stream[i + 1], b'*' | b'd' | b'D' | b'L')
                && (i == 0 || stream[i - 1].is_ascii_whitespace())
            {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                i += 2;
                continue;
            }
        }
        i += 1;
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn extract_pdf_text_preview(raw: &[u8]) -> Option<Vec<String>> {
    if !raw.starts_with(b"%PDF-") {
        return None;
    }
    let mut combined = String::new();
    // Extract optional `/Title (...)` or `/Title <...>` metadata.
    if let Some(pos) = find_bytes(raw, b"/Title") {
        let mut cur = pos + 6;
        while cur < raw.len() && raw[cur].is_ascii_whitespace() {
            cur += 1;
        }
        if cur < raw.len() && raw[cur] == b'(' {
            let (title, _) = parse_pdf_literal_string(raw, cur + 1);
            if !title.trim().is_empty() {
                combined.push_str(&title);
                combined.push('\n');
            }
        } else if cur + 1 < raw.len() && raw[cur] == b'<' && raw[cur + 1] != b'<' {
            let (title, _) = parse_pdf_hex_string(raw, cur + 1);
            if !title.trim().is_empty() {
                combined.push_str(&title);
                combined.push('\n');
            }
        }
    }

    let mut pos = 0usize;
    let mut streams_scanned = 0usize;
    while pos < raw.len()
        && streams_scanned < 64
        && combined.len() < DIFF_PDF_TOTAL_TEXT_MAX_BYTES
    {
        let Some(rel) = find_bytes(&raw[pos..], b"stream") else {
            break;
        };
        let s_pos = pos + rel;
        let dict_start = s_pos.saturating_sub(512);
        let dict_slice = &raw[dict_start..s_pos];
        let mut data_start = s_pos + 6;
        if data_start < raw.len() && raw[data_start] == b'\r' {
            data_start += 1;
        }
        if data_start < raw.len() && raw[data_start] == b'\n' {
            data_start += 1;
        } else {
            pos = s_pos + 6;
            continue;
        }
        let Some(end_rel) = find_bytes(&raw[data_start..], b"endstream") else {
            break;
        };
        let mut data_end = data_start + end_rel;
        while data_end > data_start && matches!(raw[data_end - 1], b'\r' | b'\n') {
            data_end -= 1;
        }
        let stream_bytes = &raw[data_start..data_end];
        streams_scanned += 1;
        let is_flate = find_bytes(dict_slice, b"/FlateDecode").is_some();
        if is_flate {
            if let Ok(inflated) =
                zip_extract::inflate_zlib_bounded(stream_bytes, DIFF_PDF_STREAM_INFLATE_MAX_BYTES)
                && (find_bytes(&inflated, b"Tj").is_some()
                    || find_bytes(&inflated, b"TJ").is_some())
            {
                parse_pdf_content_stream_text(
                    &inflated,
                    &mut combined,
                    DIFF_PDF_TOTAL_TEXT_MAX_BYTES,
                );
            }
        } else if find_bytes(stream_bytes, b"Tj").is_some()
            || find_bytes(stream_bytes, b"TJ").is_some()
        {
            parse_pdf_content_stream_text(
                stream_bytes,
                &mut combined,
                DIFF_PDF_TOTAL_TEXT_MAX_BYTES,
            );
        }
        pos = data_start + end_rel + 9;
    }
    let lines = normalize_diff_lines(&combined);
    (!lines.is_empty()).then_some(lines)
}

fn extract_text_lines_for_diff(path: &Path, ext: &str, file_size: u64) -> Option<Vec<String>> {
    if file_size == 0 || !is_diffable_doc_ext(ext) {
        return None;
    }
    match ext {
        "md" | "markdown" | "txt" => {
            let bytes = read_prefix_readonly(path, DIFF_TEXT_MAX_BYTES)?;
            if bytes.is_empty() {
                return None;
            }
            let bad_ctrl = bytes
                .iter()
                .filter(|&&b| b == 0 || (b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t')))
                .count();
            if bad_ctrl * 20 > bytes.len() {
                return None;
            }
            let text = String::from_utf8_lossy(&bytes);
            let lines = normalize_diff_lines(&text);
            (!lines.is_empty()).then_some(lines)
        }
        "docx" => {
            if file_size > DIFF_DOCX_MAX_FILE_BYTES {
                return None;
            }
            let xml = zip_extract::read_zip_member_bytes(
                &verbatim_fs_path(path),
                "word/document.xml",
                DIFF_DOCX_XML_MAX_BYTES,
            )
            .ok()
            .flatten()?;
            let text = extract_docx_xml_text(&xml);
            let lines = normalize_diff_lines(&text);
            (!lines.is_empty()).then_some(lines)
        }
        "pdf" => {
            if file_size > DIFF_PDF_MAX_FILE_BYTES {
                return None;
            }
            let bytes = read_prefix_readonly(path, DIFF_PDF_READ_MAX_BYTES)?;
            extract_pdf_text_preview(&bytes)
        }
        _ => None,
    }
}

fn diff_line_salience(line: &str) -> i32 {
    let mut score = 0i32;
    let trimmed = line.trim();
    if trimmed.starts_with('#')
        || trimmed.starts_with("一、")
        || trimmed.starts_with("二、")
        || trimmed.starts_with("三、")
        || trimmed.starts_with("1.")
        || trimmed.starts_with("2.")
    {
        score += 40;
    }
    for kw in [
        "决策", "结论", "决定", "待办", "风险", "预算", "金额", "里程碑", "上线", "修复",
        "变更", "方案", "目标", "截止", "评审", "验收", "TODO", "KPI",
    ] {
        if trimmed.contains(kw) {
            score += 25;
            break;
        }
    }
    if trimmed.chars().any(|c| c.is_ascii_digit())
        && (trimmed.contains('%')
            || trimmed.contains('万')
            || trimmed.contains('元')
            || trimmed.contains('天')
            || trimmed.contains("小时"))
    {
        score += 15;
    }
    let len = trimmed.chars().count();
    if (10..=90).contains(&len) {
        score += 10;
    } else if len < 4 {
        score -= 30;
    }
    score
}

fn format_size_delta_zh(prev_size: u64, curr_size: u64) -> String {
    let diff = curr_size as i128 - prev_size as i128;
    if diff == 0 {
        return "体积未变化".into();
    }
    let sign = if diff > 0 { "+" } else { "-" };
    let abs = diff.unsigned_abs();
    if abs >= 1024 * 1024 {
        format!("{sign}{:.1} MB", abs as f64 / (1024.0 * 1024.0))
    } else if abs >= 1024 {
        format!("{sign}{:.1} KB", abs as f64 / 1024.0)
    } else {
        format!("{sign}{abs} B")
    }
}

fn format_semantic_change_snippet(
    prev_lines: Option<&[String]>,
    curr_lines: Option<&[String]>,
    prev_size: u64,
    curr_size: u64,
) -> String {
    if let (Some(prev), Some(curr)) = (prev_lines, curr_lines) {
        let prev_set: BTreeSet<&str> = prev.iter().map(String::as_str).collect();
        let curr_set: BTreeSet<&str> = curr.iter().map(String::as_str).collect();
        let mut added: Vec<(usize, &str)> = curr
            .iter()
            .enumerate()
            .filter(|(_, l)| !prev_set.contains(l.as_str()))
            .map(|(idx, l)| (idx, l.as_str()))
            .collect();
        let mut removed: Vec<(usize, &str)> = prev
            .iter()
            .enumerate()
            .filter(|(_, l)| !curr_set.contains(l.as_str()))
            .map(|(idx, l)| (idx, l.as_str()))
            .collect();

        if !added.is_empty() || !removed.is_empty() {
            let add_n = added.len();
            let rem_n = removed.len();
            added.sort_by(|a, b| diff_line_salience(b.1).cmp(&diff_line_salience(a.1)).then(a.0.cmp(&b.0)));
            removed.sort_by(|a, b| diff_line_salience(b.1).cmp(&diff_line_salience(a.1)).then(a.0.cmp(&b.0)));
            let mut out = if add_n > 0 && rem_n > 0 {
                format!("变更摘要（新增 {add_n} 处，移除 {rem_n} 处）：")
            } else if add_n > 0 {
                format!("变更摘要（新增 {add_n} 处内容）：")
            } else {
                format!("变更摘要（移除 {rem_n} 处内容）：")
            };
            let take_add = if rem_n > 0 { 2 } else { 3 };
            for (_, line) in added.into_iter().take(take_add) {
                out.push_str(&format!("\n· + {}", truncate_chars_ellipsis(line, 80)));
            }
            let take_rem = if add_n > 0 { 1 } else { 2 };
            for (_, line) in removed.into_iter().take(take_rem) {
                out.push_str(&format!("\n· - {}", truncate_chars_ellipsis(line, 80)));
            }
            return out;
        }
        let delta = format_size_delta_zh(prev_size, curr_size);
        return if prev_size != curr_size {
            format!("变更摘要：文档已重新保存（大小变化 {delta}，正文核心段落未见增删）")
        } else {
            "变更摘要：文档已重新保存（正文未检测到新增或删除）".into()
        };
    }

    let delta = format_size_delta_zh(prev_size, curr_size);
    if let Some(curr) = curr_lines
        && !curr.is_empty()
    {
        let mut ranked: Vec<(usize, &str)> = curr
            .iter()
            .enumerate()
            .map(|(i, l)| (i, l.as_str()))
            .collect();
        ranked.sort_by(|a, b| diff_line_salience(b.1).cmp(&diff_line_salience(a.1)).then(a.0.cmp(&b.0)));
        let mut out = format!("变更摘要（文档已更新，大小变化 {delta}）：");
        for (_, line) in ranked.into_iter().take(2) {
            out.push_str(&format!("\n· {}", truncate_chars_ellipsis(line, 80)));
        }
        return out;
    }
    format!("变更摘要：文档已更新（大小变化 {delta}）")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateDisposition {
    ReadyFresh,
    RetryDeprioritized,
    SaveStormCoalesced,
    BackedOff,
    Quarantined,
}

fn watched_resilience_store() -> &'static Mutex<WatchedFolderResilienceStore> {
    static STORE: OnceLock<Mutex<WatchedFolderResilienceStore>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(WatchedFolderResilienceStore::default()))
}

/// Read-only check for Office / WPS / LibreOffice atomic-save sibling lock or temp files
/// (`~$<name>`, Word's 2-char-truncated `~$` lock, `.~lock.<name>#`, or Word `~WRL*.tmp`).
/// When present, a momentarily missing tracked document is deferred instead of falsely
/// soft-deleting its KG node & timeline entry mid-save.
fn has_sibling_office_lock_or_temp(folder_root: &Path, rel_path: &str) -> bool {
    let rel = Path::new(rel_path);
    let Some(file_name) = rel.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let ext = rel
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let is_office_ext = matches!(
        ext.as_str(),
        "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "wps" | "et" | "dps" | "odt" | "ods" | "odp"
    );
    let parent = match rel.parent() {
        Some(p) if !p.as_os_str().is_empty() => folder_root.join(p),
        _ => folder_root.to_path_buf(),
    };
    let Ok(entries) = std::fs::read_dir(verbatim_fs_path(&parent)) else {
        return false;
    };
    let target_low = file_name.to_ascii_lowercase();
    let exact_office_lock = format!("~${target_low}");
    let exact_libre_lock = format!(".~lock.{target_low}#");
    // Word replaces first 2 chars with `~$` when stem >= 7 chars (e.g. `BudgetReport.docx` -> `~$dgetReport.docx`).
    let word_trunc_tail: Option<String> = {
        let chars: Vec<char> = target_low.chars().collect();
        (chars.len() > 6).then(|| chars[2..].iter().collect())
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name == exact_office_lock || name == exact_libre_lock {
            return true;
        }
        if let Some(ref tail) = word_trunc_tail
            && name.starts_with("~$")
            && name[2..] == *tail
        {
            return true;
        }
        if is_office_ext && name.starts_with("~wrl") && name.ends_with(".tmp") {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone)]
struct TrackedFileSnapshot {
    rel_path: String,
    abs_path: String,
    file_name: String,
    ext: String,
    size_bytes: u64,
    mtime_ms: i64,
    category: String,
    group_key: String,
    project_title: String,
    importance: String,
    is_parseable: bool,
    is_large: bool,
    is_meeting: bool,
}

#[derive(Debug, Clone)]
struct StoredTrackedFile {
    size_bytes: u64,
    mtime_ms: i64,
}

fn read_mtime_ms(path: &Path) -> i64 {
    std::fs::symlink_metadata(verbatim_fs_path(path))
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64)
}

fn watched_err() -> UiError {
    error("watched_folder_storage_error", "监听文件夹记录读写失败，请稍后重试。")
}

pub(crate) fn count_watched_folders(kb: &KbStore) -> Result<usize, UiError> {
    if !kb.is_readable() {
        return Ok(0);
    }
    let count = kb
        .storage_reader()
        .query(|db| {
            db.query_row("SELECT COUNT(*) FROM kbg_watched_folders", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .map_err(|_| watched_err())?;
    Ok(count.max(0) as usize)
}

pub(crate) fn list_watched_folders_from_kb(kb: &KbStore) -> Result<Vec<WatchedFolderItem>, UiError> {
    if !kb.is_readable() {
        return Ok(Vec::new());
    }
    kb.storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT id,path,name,auto_parse_new,large_file_threshold_mb,last_scan_ms,last_added,last_modified,last_removed,total_tracked_files,created_at
                 FROM kbg_watched_folders
                 ORDER BY created_at DESC",
                [],
                |r| {
                    Ok(WatchedFolderItem {
                        id: r.get(0)?,
                        path: r.get(1)?,
                        name: r.get(2)?,
                        auto_parse_new: r.get::<_, i32>(3)? != 0,
                        large_file_threshold_mb: r.get::<_, i64>(4)?.max(1) as u64,
                        last_scan_ms: r.get(5)?,
                        last_added: r.get::<_, i64>(6)?.max(0) as u32,
                        last_modified: r.get::<_, i64>(7)?.max(0) as u32,
                        last_removed: r.get::<_, i64>(8)?.max(0) as u32,
                        total_tracked_files: r.get::<_, i64>(9)?.max(0) as u32,
                        created_at: r.get(10)?,
                    })
                },
            )
        })
        .map_err(|_| watched_err())
}

fn load_tracked_files(
    kb: &KbStore,
    folder_id: &str,
) -> Result<BTreeMap<String, StoredTrackedFile>, UiError> {
    let rows = kb
        .storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT rel_path,size_bytes,mtime_ms FROM kbg_watched_folder_files WHERE folder_id=?1",
                [folder_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        StoredTrackedFile {
                            size_bytes: r.get::<_, i64>(1)?.max(0) as u64,
                            mtime_ms: r.get(2)?,
                        },
                    ))
                },
            )
        })
        .map_err(|_| watched_err())?;
    Ok(rows.into_iter().collect())
}

/// Runs pure read-only structural triage using `folder_organizer.rs` rules
/// (noise exclusion, 100MB large file threshold, PARA classification, cross-folder merge).
fn collect_folder_snapshot(
    folder_path: &Path,
    threshold_mb: u64,
) -> Result<(String, String, Vec<TrackedFileSnapshot>), UiError> {
    let stored = analyze_folder_readonly(folder_path, Some(threshold_mb))?;
    let root_path_key = stored.plan.root_path.clone();
    let root_name = stored.plan.root_name.clone();

    let group_meta: BTreeMap<&str, (&str, &str, &str)> = stored
        .plan
        .groups
        .iter()
        .map(|g| {
            (
                g.id.as_str(),
                (
                    g.category.as_str(),
                    g.canonical_name.as_str(),
                    g.importance.as_str(),
                ),
            )
        })
        .collect();

    let mut out = Vec::new();
    for f in &stored.files {
        if f.is_noise {
            continue;
        }
        let (raw_cat, canonical_name, group_imp) = group_meta
            .get(f.group_id.as_str())
            .copied()
            .unwrap_or(("knowledge", f.raw_topic_label.as_str(), f.importance.as_str()));
        if matches!(raw_cat, "noise" | "unrelated") {
            continue;
        }
        let effective_cat = if raw_cat == "project" {
            "project"
        } else {
            "knowledge"
        };
        let mtime_ms = read_mtime_ms(Path::new(&f.abs_path));
        out.push(TrackedFileSnapshot {
            rel_path: f.rel_path.clone(),
            abs_path: f.abs_path.clone(),
            file_name: f.file_name.clone(),
            ext: f.ext.clone(),
            size_bytes: f.size_bytes,
            mtime_ms,
            category: effective_cat.to_owned(),
            group_key: format!("{root_path_key}::{canonical_name}"),
            project_title: canonical_name.to_owned(),
            importance: if f.importance.is_empty() {
                group_imp.to_owned()
            } else {
                f.importance.clone()
            },
            is_parseable: f.is_parseable,
            is_large: f.is_large,
            is_meeting: f.is_meeting,
        });
    }
    Ok((root_path_key, root_name, out))
}

fn sync_incremental_kg(
    kb: &KbStore,
    root_path_key: &str,
    root_name: &str,
    changed_files: &[&TrackedFileSnapshot],
    change_diffs: &BTreeMap<String, String>,
    removed_rel_paths: &[String],
    ts: i64,
) -> Result<(u32, u32), UiError> {
    let mut nodes_updated = 0u32;
    let mut edges_updated = 0u32;

    // Batch soft-delete stale doc nodes & timeline entries for removed files
    // (never touches user files or unrelated KG/timeline entries).
    if !removed_rel_paths.is_empty() {
        let removed_ids: Vec<String> = removed_rel_paths
            .iter()
            .map(|rel| format!("kb-folder-doc:{}", short_hash(&format!("{root_path_key}::{rel}"))))
            .collect();
        nodes_updated += kb.soft_delete_nodes_batch(&removed_ids, ts, true)?;
        let removed_tl_keys: Vec<String> = removed_rel_paths
            .iter()
            .map(|rel| format!("wf-file:{}", short_hash(&format!("{root_path_key}::{rel}"))))
            .collect();
        kb.soft_delete_timeline_entries_by_dedupe_keys_batch(&removed_tl_keys, ts, true)?;
    }

    let supported_changed: Vec<&TrackedFileSnapshot> = changed_files
        .iter()
        .copied()
        .filter(|f| f.is_parseable && !f.is_large)
        .collect();
    if supported_changed.is_empty() {
        return Ok((nodes_updated, edges_updated));
    }

    let mut active_lookup = ActiveKbNodeLookup::load(kb);
    let mut planned_nodes: BTreeMap<String, StoredKbNode> = BTreeMap::new();
    let mut planned_edges: BTreeMap<String, StoredKbEdge> = BTreeMap::new();
    let mut planned_timeline: BTreeMap<String, StoredTimelineEntry> = BTreeMap::new();
    let stage_node = |map: &mut BTreeMap<String, StoredKbNode>, node: StoredKbNode| {
        let id = node.id.clone();
        let merged = merge_idempotent_node(map.remove(&id), node);
        map.insert(id, merged);
    };
    let stage_edge = |map: &mut BTreeMap<String, StoredKbEdge>, edge: StoredKbEdge| {
        map.insert(edge.id.clone(), edge);
    };

    let all_ts: Vec<i64> = supported_changed
        .iter()
        .filter_map(|f| {
            effective_file_work_ms((f.mtime_ms > 0).then_some(f.mtime_ms), &f.rel_path, &f.file_name, ts)
        })
        .collect();
    let root_temporal = compute_group_temporal_stats(&all_ts, ts);
    let root_work_ms = root_temporal.anchor_work_ms.unwrap_or(ts).min(ts);
    let root_created_ms = root_temporal
        .earliest_modified_ms
        .unwrap_or(root_work_ms)
        .min(root_work_ms);
    let mut root_tags = vec!["工作区".into(), "监听目录".into()];
    if root_temporal.is_historical {
        root_tags.push("历史阶段资料".into());
    }
    if let Some(ref ym) = root_temporal.dominant_ym_tag {
        root_tags.push(ym.clone());
    }
    let root_node_id = format!("kb-folder-root:{}", short_hash(root_path_key));
    stage_node(
        &mut planned_nodes,
        StoredKbNode {
            id: root_node_id.clone(),
            kind: "topic".into(),
            title: root_name.to_owned(),
            summary: format!("监听同步工作区目录（{root_path_key}）"),
            tags: root_tags,
            aliases: vec![root_path_key.to_owned()],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "curated".into(),
            evidence_ids: Vec::new(),
            created_ms: root_created_ms,
            updated_ms: root_work_ms,
            deleted: false,
        },
    );
    active_lookup.remember("topic", root_name, &root_node_id, "curated");
    nodes_updated += 1;

    let mut group_ts_map: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for f in &supported_changed {
        if let Some(wms) =
            effective_file_work_ms((f.mtime_ms > 0).then_some(f.mtime_ms), &f.rel_path, &f.file_name, ts)
        {
            group_ts_map.entry(f.group_key.clone()).or_default().push(wms);
        }
    }

    let mut ensured_groups: BTreeSet<String> = BTreeSet::new();
    for f in supported_changed {
        let g_stats = group_ts_map
            .get(&f.group_key)
            .map(|v| compute_group_temporal_stats(v, ts))
            .unwrap_or_default();
        let g_work_ms = g_stats.anchor_work_ms.unwrap_or(ts).min(ts);
        let g_created_ms = g_stats.earliest_modified_ms.unwrap_or(g_work_ms).min(g_work_ms);

        let (node_prefix, node_kind, mut base_tags) = if f.category == "project" {
            let mut tags = if g_stats.is_historical {
                vec![
                    "历史阶段项目".to_owned(),
                    "项目".to_owned(),
                    "历史阶段资料".to_owned(),
                ]
            } else {
                vec!["推进项目".to_owned(), "项目".to_owned()]
            };
            tags.push(format!("重要度:{}", importance_label_zh(&f.importance)));
            tags.push("监听目录".to_owned());
            ("kb-folder-proj:", "project", tags)
        } else {
            let mut tags = vec![
                "知识资料".to_owned(),
                "参考规范".to_owned(),
                "监听目录".to_owned(),
            ];
            if g_stats.is_historical {
                tags.push("历史阶段资料".to_owned());
            }
            ("kb-folder-know:", "topic", tags)
        };
        if let Some(ref ym) = g_stats.dominant_ym_tag
            && !base_tags.contains(ym)
        {
            base_tags.push(ym.clone());
        }
        if let Some(ref zh) = g_stats.dominant_zh_tag
            && !base_tags.contains(zh)
        {
            base_tags.push(zh.clone());
        }
        let default_group_node_id = format!("{node_prefix}{}", short_hash(&f.group_key));
        let group_node_id = active_lookup
            .find(node_kind, &f.project_title)
            .filter(|id| id != &root_node_id)
            .unwrap_or(default_group_node_id);
        if ensured_groups.insert(group_node_id.clone()) {
            let period_note = match &g_stats.dominant_period {
                Some(p) if g_stats.is_historical => format!("；主要工作时间：{p}（历史阶段）"),
                Some(p) => format!("；主要工作时间：{p}"),
                None => String::new(),
            };
            stage_node(
                &mut planned_nodes,
                StoredKbNode {
                    id: group_node_id.clone(),
                    kind: node_kind.into(),
                    title: f.project_title.clone(),
                    summary: format!("监听目录「{root_name}」下的增量同步专题{period_note}"),
                    tags: base_tags,
                    aliases: Vec::new(),
                    project_id: if node_kind == "project" {
                        Some(group_node_id.clone())
                    } else {
                        None
                    },
                    role: None,
                    identity: None,
                    verified: true,
                    origin: "curated".into(),
                    evidence_ids: Vec::new(),
                    created_ms: g_created_ms,
                    updated_ms: g_work_ms,
                    deleted: false,
                },
            );
            active_lookup.remember(node_kind, &f.project_title, &group_node_id, "curated");
            stage_edge(
                &mut planned_edges,
                build_folder_edge(&group_node_id, &root_node_id, "part_of", "隶属于", g_work_ms),
            );
            nodes_updated += 1;
            edges_updated += 1;
        }

        let doc_node_id = format!(
            "kb-folder-doc:{}",
            short_hash(&format!("{root_path_key}::{}", f.rel_path))
        );
        let doc_work_ms =
            effective_file_work_ms((f.mtime_ms > 0).then_some(f.mtime_ms), &f.rel_path, &f.file_name, ts)
                .unwrap_or(g_work_ms)
                .min(ts);
        let doc_is_historical =
            g_stats.is_historical || ts.saturating_sub(doc_work_ms) > HISTORICAL_AGE_MS;
        let (child_kind, child_rel, child_rel_label) = if f.is_meeting {
            ("event", "meeting_of", "项目会议")
        } else if f.category == "knowledge" {
            ("document", "reference_for", "参考资料")
        } else {
            ("document", "belongs_to", "归属项目")
        };
        let mut doc_tags = vec![
            format!("重要度:{}", importance_label_zh(&f.importance)),
            "监听目录".to_owned(),
        ];
        if doc_is_historical {
            doc_tags.push("历史阶段资料".to_owned());
        }
        let doc_date_note = if let Some((dy, dm, _, ref ddate, _)) = shanghai_ymd_hm(doc_work_ms) {
            let ym = format!("{dy:04}-{dm:02}");
            if !doc_tags.contains(&ym) {
                doc_tags.push(ym);
            }
            if doc_is_historical {
                format!("；修改于 {ddate}，历史阶段")
            } else {
                format!("；修改于 {ddate}")
            }
        } else {
            String::new()
        };
        let tl_dedupe_key = format!(
            "wf-file:{}",
            short_hash(&format!("{root_path_key}::{}", f.rel_path))
        );
        let (tl_date, tl_time) = shanghai_ymd_hm(doc_work_ms)
            .map(|(_, _, _, d, t)| (d, t))
            .unwrap_or_else(|| {
                let dt = chrono::DateTime::from_timestamp_millis(doc_work_ms)
                    .unwrap_or_else(chrono::Utc::now)
                    .with_timezone(&chrono_tz::Asia::Shanghai);
                (dt.format("%Y-%m-%d").to_string(), dt.format("%H:%M").to_string())
            });
        let tl_entry_type = if f.is_meeting { "meeting" } else { "document" };
        let tl_title = format!("{} · {}", f.project_title, f.file_name);
        let mut tl_body = format!(
            "监听目录「{root_name}」同步资料\n路径：{}（{}）{}",
            f.rel_path,
            format_size_mb(f.size_bytes),
            doc_date_note
        );
        if let Some(diff_snippet) = change_diffs.get(&f.rel_path)
            && !diff_snippet.is_empty()
        {
            tl_body.push('\n');
            tl_body.push_str(diff_snippet);
            tl_body = truncate_chars_ellipsis(&tl_body, TIMELINE_BODY_MAX_CHARS);
        }
        planned_timeline.insert(
            tl_dedupe_key.clone(),
            StoredTimelineEntry {
                id: EntityId::new(),
                entry_type: tl_entry_type.into(),
                source_type: "import".into(),
                title: tl_title,
                body: tl_body,
                occurred_date: tl_date,
                occurred_time: tl_time,
                occurred_ms: doc_work_ms,
                tags: doc_tags.clone(),
                project_id: if node_kind == "project" {
                    Some(group_node_id.clone())
                } else {
                    None
                },
                person_ids: Vec::new(),
                todo_status: None,
                source_ref: None,
                extra_source_refs: Vec::new(),
                source_label: Some(format!("监听目录 · {root_name}")),
                dedupe_key: Some(tl_dedupe_key),
                created_ms: doc_work_ms,
                updated_ms: ts,
                deleted: false,
            },
        );
        stage_node(
            &mut planned_nodes,
            StoredKbNode {
                id: doc_node_id.clone(),
                kind: child_kind.into(),
                title: f.file_name.clone(),
                summary: format!("路径：{}（{}）{}", f.rel_path, format_size_mb(f.size_bytes), doc_date_note),
                tags: doc_tags,
                aliases: vec![f.rel_path.clone()],
                project_id: if node_kind == "project" {
                    Some(group_node_id.clone())
                } else {
                    None
                },
                role: None,
                identity: None,
                verified: true,
                origin: "curated".into(),
                evidence_ids: Vec::new(),
                created_ms: doc_work_ms,
                updated_ms: doc_work_ms,
                deleted: false,
            },
        );
        stage_edge(
            &mut planned_edges,
            build_folder_edge(
                &doc_node_id,
                &group_node_id,
                child_rel,
                child_rel_label,
                doc_work_ms,
            ),
        );
        nodes_updated += 1;
        edges_updated += 1;
    }

    let planned_ids: Vec<String> = planned_nodes.keys().cloned().collect();
    let mut existing_by_id: BTreeMap<String, StoredKbNode> = kb
        .get_nodes_by_ids(&planned_ids)
        .unwrap_or_default()
        .into_iter()
        .map(|n| (n.id.clone(), n))
        .collect();
    let final_nodes: Vec<StoredKbNode> = planned_nodes
        .into_values()
        .map(|node| {
            let existing = existing_by_id.remove(&node.id);
            merge_idempotent_node(existing, node)
        })
        .collect();
    let final_edges: Vec<StoredKbEdge> = planned_edges.into_values().collect();
    kb.upsert_nodes_and_edges_batch(&final_nodes, &final_edges, "watched_folder_kg_sync", true)?;
    if !planned_timeline.is_empty() {
        let final_timeline: Vec<StoredTimelineEntry> = planned_timeline.into_values().collect();
        kb.upsert_timeline_entries_batch(
            &final_timeline,
            "watched_folder_timeline_sync",
            true,
        )?;
    }

    Ok((nodes_updated, edges_updated))
}

#[derive(Debug, Default)]
struct EnqueueOutcome {
    queued_for_parse: u32,
    accepted_rel_paths: BTreeSet<String>,
    /// Per-file freeze/open failures (`rel_path -> issue_code`), excluding normal
    /// 64-file / 64 MiB batch cap deferrals so corrupt/locked files can back off or
    /// quarantine without starving healthy siblings.
    failed_rel_paths: BTreeMap<String, String>,
}

fn watched_per_file_max_bytes_for_ext(ext: &str) -> u64 {
    match ext {
        "png" | "jpg" | "jpeg" => 6 * 1024 * 1024,
        "wav" | "mp3" | "flac" | "ogg" => WATCHED_PER_FILE_MAX_BYTES,
        _ => 16 * 1024 * 1024,
    }
}

fn is_parse_eligible(f: &TrackedFileSnapshot) -> bool {
    f.is_parseable
        && !f.is_large
        && is_native_batch_ext(&f.ext)
        && f.size_bytes > 0
        && f.size_bytes <= watched_per_file_max_bytes_for_ext(&f.ext)
}

fn file_metadata_stable(f: &TrackedFileSnapshot) -> bool {
    let pb = PathBuf::from(&f.abs_path);
    let Ok(meta) = std::fs::symlink_metadata(verbatim_fs_path(&pb)) else {
        return false;
    };
    if !meta.is_file() || meta.len() != f.size_bytes {
        return false;
    }
    let cur_mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64);
    cur_mtime == f.mtime_ms
}

fn select_parse_candidates<'a>(
    candidates: &[&'a TrackedFileSnapshot],
) -> Vec<&'a TrackedFileSnapshot> {
    let mut selected = Vec::new();
    let mut queued_bytes = 0u64;
    for &f in candidates {
        if !is_parse_eligible(f) {
            continue;
        }
        if selected.len() >= WATCHED_PARSE_MAX_FILES
            || queued_bytes.saturating_add(f.size_bytes) > WATCHED_PARSE_MAX_BYTES
        {
            break;
        }
        if file_metadata_stable(f) {
            queued_bytes = queued_bytes.saturating_add(f.size_bytes);
            selected.push(f);
        }
    }
    selected
}

fn freeze_parse_candidates(
    selected: &[&TrackedFileSnapshot],
) -> Result<(FrozenBatch, BTreeSet<String>, BTreeMap<String, String>), UiError> {
    let mut selected_paths: Vec<PathBuf> = Vec::with_capacity(selected.len());
    let mut path_to_rel: BTreeMap<PathBuf, String> = BTreeMap::new();
    for f in selected {
        let pb = PathBuf::from(&f.abs_path);
        path_to_rel.insert(pb.clone(), f.rel_path.clone());
        selected_paths.push(pb);
    }
    let frozen = FrozenBatch::from_files(&selected_paths)?;
    let accepted_rel_paths: BTreeSet<String> = frozen
        .accepted_paths()
        .iter()
        .filter_map(|p| path_to_rel.get(p).cloned())
        .collect();
    let mut failed_rel_paths = BTreeMap::new();
    for f in selected {
        if accepted_rel_paths.contains(&f.rel_path) {
            continue;
        }
        let issue_code = frozen
            .preview
            .issues
            .iter()
            .find(|iss| iss.name == f.file_name)
            .map(|iss| iss.code.as_str())
            .unwrap_or("import_selection_unavailable");
        if issue_code != "batch_bytes_limit" {
            failed_rel_paths.insert(f.rel_path.clone(), issue_code.to_owned());
        }
    }
    Ok((frozen, accepted_rel_paths, failed_rel_paths))
}

fn enqueue_new_parseable_docs(
    profile: &Arc<LocalProfile>,
    batch_staging: &BatchStaging,
    imports: &Arc<DesktopImports>,
    candidates: &[&TrackedFileSnapshot],
) -> EnqueueOutcome {
    if candidates.is_empty() || !imports.ready() {
        return EnqueueOutcome::default();
    }
    let selected = select_parse_candidates(candidates);
    if selected.is_empty() {
        return EnqueueOutcome::default();
    }
    let (frozen, accepted_rel_paths, failed_rel_paths) = match freeze_parse_candidates(&selected) {
        Ok(res) => res,
        Err(err) => {
            eprintln!(
                "watched_folders: FrozenBatch::from_files failed (files={}): [{}] {}",
                selected.len(),
                err.code,
                err.message
            );
            return EnqueueOutcome::default();
        }
    };
    if frozen.preview.files.is_empty() {
        return EnqueueOutcome {
            queued_for_parse: 0,
            accepted_rel_paths,
            failed_rel_paths,
        };
    }
    let staged = match batch_staging.stage(frozen) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "watched_folders: batch_staging.stage failed (files={}): [{}] {}",
                selected.len(),
                err.code,
                err.message
            );
            return EnqueueOutcome::default();
        }
    };
    let policy_epoch = profile
        .policy()
        .cache_stamp()
        .map(|s| s.epochs.policy)
        .unwrap_or(1);
    match imports.adopt_batch(batch_staging, staged.id, ImportUse::Background, policy_epoch) {
        Ok(batch) => EnqueueOutcome {
            queued_for_parse: batch.items.len() as u32,
            accepted_rel_paths,
            failed_rel_paths,
        },
        Err(err) => {
            eprintln!(
                "watched_folders: adopt_batch failed (staged={}, files={}): [{}] {}",
                staged.id,
                selected.len(),
                err.code,
                err.message
            );
            let _ = batch_staging.discard(staged.id);
            EnqueueOutcome::default()
        }
    }
}

/// Ensures `ScannedFileRecord` stays referenced cleanly (no unused import).
fn _assert_scanned_type(_: Option<&ScannedFileRecord>) {}

impl DesktopRoot {
    pub(crate) fn list_watched_folders_impl(&self) -> Result<DesktopView, UiError> {
        let folders = list_watched_folders_from_kb(self.kb_store_ref())?;
        Ok(DesktopView::WatchedFolders { folders })
    }

    pub(crate) fn add_watched_folder_impl(
        &self,
        raw_path: &str,
        auto_parse_new: Option<bool>,
        large_file_threshold_mb: Option<u64>,
    ) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再添加监听文件夹。",
            ));
        }
        let canonical = validate_local_directory(Path::new(raw_path.trim()))?;
        let display_path = clean_display_path(&canonical);
        let threshold_mb = large_file_threshold_mb
            .unwrap_or(DEFAULT_LARGE_FILE_THRESHOLD_MB)
            .clamp(1, 102_400);
        let auto_parse = auto_parse_new.unwrap_or(false);
        let ts = now_ms();

        let (root_path_key, root_name, snapshot) =
            collect_folder_snapshot(&canonical, threshold_mb)?;
        let kb = self.kb_store_ref();

        // Reuse existing folder ID if the same canonical directory is already registered.
        let existing_id = list_watched_folders_from_kb(kb)?
            .into_iter()
            .find(|f| f.path.eq_ignore_ascii_case(&display_path))
            .map(|f| f.id);
        let folder_id = existing_id.unwrap_or_else(|| format!("wf-{}", RunId::new()));
        let total_tracked = snapshot.len() as u32;

        // Build initial idempotent KG structure (READ-ONLY on user disk).
        let snap_refs: Vec<&TrackedFileSnapshot> = snapshot.iter().collect();
        let no_diffs = BTreeMap::new();
        let _ = sync_incremental_kg(
            kb,
            &root_path_key,
            &root_name,
            &snap_refs,
            &no_diffs,
            &[],
            ts,
        )?;
        // Seed bounded read-only text baselines for diffable docs so subsequent edits record
        // concise semantic change snippets on their ADR-003 timeline entries.
        let mut seeded_baselines: Vec<(String, Option<Vec<String>>, u64)> = Vec::new();
        for f in snapshot
            .iter()
            .filter(|f| f.is_parseable && !f.is_large && is_diffable_doc_ext(&f.ext))
            .take(DIFF_MAX_SEED_ON_ADD)
        {
            let lines = extract_text_lines_for_diff(Path::new(&f.abs_path), &f.ext, f.size_bytes);
            seeded_baselines.push((f.rel_path.clone(), lines, f.size_bytes));
        }
        if !seeded_baselines.is_empty()
            && let Ok(mut store) = watched_resilience_store().lock()
        {
            for (rel, lines, size_bytes) in seeded_baselines {
                store.seed_baseline(&folder_id, &rel, lines, size_bytes);
            }
        }

        kb.commit_kbg("watched_folder_add", &(&folder_id, &display_path), |tx| {
            tx.execute(
                "INSERT INTO kbg_watched_folders(id,path,name,auto_parse_new,large_file_threshold_mb,last_scan_ms,last_added,last_modified,last_removed,total_tracked_files,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,0,0,?7,?6)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name,auto_parse_new=excluded.auto_parse_new,large_file_threshold_mb=excluded.large_file_threshold_mb,last_scan_ms=excluded.last_scan_ms,last_added=excluded.last_added,last_modified=0,last_removed=0,total_tracked_files=excluded.total_tracked_files",
                rusqlite::params![
                    folder_id,
                    display_path,
                    root_name,
                    i32::from(auto_parse),
                    threshold_mb as i64,
                    ts,
                    i64::from(total_tracked),
                ],
            )?;
            tx.execute(
                "DELETE FROM kbg_watched_folder_files WHERE folder_id=?1",
                [&folder_id],
            )?;
            for f in &snapshot {
                tx.execute(
                    "INSERT INTO kbg_watched_folder_files(folder_id,rel_path,size_bytes,mtime_ms,category,project_title,updated_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    rusqlite::params![
                        folder_id,
                        f.rel_path,
                        f.size_bytes as i64,
                        f.mtime_ms,
                        f.category,
                        f.project_title,
                        ts,
                    ],
                )?;
            }
            Ok(serde_json::json!({"folder_id": folder_id, "tracked": total_tracked}))
        })?;

        let folders = list_watched_folders_from_kb(kb)?;
        Ok(DesktopView::WatchedFolders { folders })
    }

    pub(crate) fn remove_watched_folder_impl(&self, raw_id: &str) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再管理监听文件夹。",
            ));
        }
        let id = raw_id.trim();
        if id.is_empty() {
            return Err(error("invalid_request", "请指定要移除的监听文件夹 ID。"));
        }
        let kb = self.kb_store_ref();
        kb.commit_kbg("watched_folder_remove", &id, |tx| {
            tx.execute(
                "DELETE FROM kbg_watched_folder_files WHERE folder_id=?1",
                [id],
            )?;
            tx.execute("DELETE FROM kbg_watched_folders WHERE id=?1", [id])?;
            Ok(serde_json::json!({"removed_id": id}))
        })?;
        if let Ok(mut store) = watched_resilience_store().lock() {
            store.remove_folder(id);
        }
        let folders = list_watched_folders_from_kb(kb)?;
        Ok(DesktopView::WatchedFolders { folders })
    }

    pub(crate) fn scan_watched_folder_impl(
        &self,
        target_id: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        self.scan_watched_folder_with_enqueuer(target_id, |candidates| {
            enqueue_new_parseable_docs(
                self.profile(),
                self.batch_staging_ref(),
                self.imports_ref(),
                candidates,
            )
        })
    }

    fn scan_watched_folder_with_enqueuer<F>(
        &self,
        target_id: Option<&str>,
        enqueuer: F,
    ) -> Result<DesktopView, UiError>
    where
        F: FnMut(&[&TrackedFileSnapshot]) -> EnqueueOutcome,
    {
        self.scan_watched_folder_with_enqueuer_at(target_id, None, enqueuer)
    }

    fn scan_watched_folder_with_enqueuer_at<F>(
        &self,
        target_id: Option<&str>,
        now_override_ms: Option<i64>,
        mut enqueuer: F,
    ) -> Result<DesktopView, UiError>
    where
        F: FnMut(&[&TrackedFileSnapshot]) -> EnqueueOutcome,
    {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再扫描监听文件夹。",
            ));
        }
        let kb = self.kb_store_ref();
        let all_folders = list_watched_folders_from_kb(kb)?;
        let targets: Vec<WatchedFolderItem> = match target_id.map(str::trim).filter(|s| !s.is_empty())
        {
            Some(want) => {
                let found: Vec<_> = all_folders.into_iter().filter(|f| f.id == want).collect();
                if found.is_empty() {
                    return Err(error("watched_folder_not_found", "未找到指定的监听文件夹。"));
                }
                found
            }
            None => all_folders,
        };

        let mut results = Vec::with_capacity(targets.len());
        for folder in targets {
            let ts = now_override_ms.unwrap_or_else(now_ms);
            let folder_path = Path::new(&folder.path);
            let canonical = match validate_local_directory(folder_path) {
                Ok(path) => path,
                Err(err) => {
                    eprintln!(
                        "watched_folders: skipping unavailable directory '{}' ({}): [{}] {}",
                        folder.name, folder.path, err.code, err.message
                    );
                    results.push(WatchedFolderScanSummary {
                        folder_id: folder.id,
                        name: folder.name.clone(),
                        path: folder.path.clone(),
                        added: 0,
                        modified: 0,
                        removed: 0,
                        unchanged: 0,
                        total_tracked_files: folder.total_tracked_files,
                        kg_nodes_updated: 0,
                        kg_edges_updated: 0,
                        queued_for_parse: 0,
                        scanned_at_ms: ts,
                        added_paths: Vec::new(),
                        modified_paths: Vec::new(),
                        removed_paths: Vec::new(),
                        summary: format!(
                            "目录「{}」暂不可访问（可能已移动、删除或未连接存储设备），已跳过本次扫描。",
                            folder.name
                        ),
                    });
                    continue;
                }
            };
            let (root_path_key, root_name, current_files) =
                match collect_folder_snapshot(&canonical, folder.large_file_threshold_mb) {
                    Ok(snap) => snap,
                    Err(err) => {
                        eprintln!(
                            "watched_folders: skipping failed snapshot '{}' ({}): [{}] {}",
                            folder.name, folder.path, err.code, err.message
                        );
                        results.push(WatchedFolderScanSummary {
                            folder_id: folder.id,
                            name: folder.name.clone(),
                            path: folder.path.clone(),
                            added: 0,
                            modified: 0,
                            removed: 0,
                            unchanged: 0,
                            total_tracked_files: folder.total_tracked_files,
                            kg_nodes_updated: 0,
                            kg_edges_updated: 0,
                            queued_for_parse: 0,
                            scanned_at_ms: ts,
                            added_paths: Vec::new(),
                            modified_paths: Vec::new(),
                            removed_paths: Vec::new(),
                            summary: format!(
                                "目录「{}」暂不可访问（扫描时读取失败），已跳过本次扫描。",
                                folder.name
                            ),
                        });
                        continue;
                    }
                };
            let prev_files = load_tracked_files(kb, &folder.id)?;

            let mut curr_rel_set: BTreeSet<String> = BTreeSet::new();
            let mut added_files: Vec<&TrackedFileSnapshot> = Vec::new();
            let mut modified_files: Vec<&TrackedFileSnapshot> = Vec::new();
            let mut unchanged_count = 0u32;

            for f in &current_files {
                curr_rel_set.insert(f.rel_path.clone());
                match prev_files.get(&f.rel_path) {
                    None => added_files.push(f),
                    Some(prev)
                        if prev.size_bytes != f.size_bytes || prev.mtime_ms != f.mtime_ms =>
                    {
                        modified_files.push(f);
                    }
                    Some(_) => {
                        unchanged_count += 1;
                    }
                }
            }
            let mut removed_paths: Vec<String> = Vec::new();
            let mut atomic_save_protected: u32 = 0;
            for rel in prev_files.keys() {
                if !curr_rel_set.contains(rel) {
                    if has_sibling_office_lock_or_temp(&canonical, rel) {
                        atomic_save_protected += 1;
                    } else {
                        removed_paths.push(rel.clone());
                    }
                }
            }
            if !removed_paths.is_empty()
                && let Ok(mut store) = watched_resilience_store().lock()
            {
                store.clear_removed_files(&folder.id, &removed_paths);
            }

            let mut changed_refs: Vec<&TrackedFileSnapshot> =
                Vec::with_capacity(added_files.len() + modified_files.len());
            changed_refs.extend(added_files.iter().copied());
            changed_refs.extend(modified_files.iter().copied());

            // Read-only bounded change-diff extraction for modified `.md`/`.txt`/`.docx`/`.pdf`
            // files. Baselines are read non-destructively here and ONLY advanced after the file
            // is actually committed into `kbg_watched_folder_files`, so deferred/save-storm/
            // backed-off re-scans always diff against the true last committed baseline.
            let mut change_diffs: BTreeMap<String, String> = BTreeMap::new();
            let mut pending_baselines: Vec<(String, Option<Vec<String>>, u64)> = Vec::new();
            for &f in added_files
                .iter()
                .filter(|f| f.is_parseable && !f.is_large && is_diffable_doc_ext(&f.ext))
                .take(DIFF_MAX_FILES_PER_SCAN)
            {
                let lines =
                    extract_text_lines_for_diff(Path::new(&f.abs_path), &f.ext, f.size_bytes);
                pending_baselines.push((f.rel_path.clone(), lines, f.size_bytes));
            }
            let mut mod_extracted: Vec<(&TrackedFileSnapshot, Option<Vec<String>>, u64)> =
                Vec::new();
            for &f in modified_files
                .iter()
                .filter(|f| f.is_parseable && !f.is_large && is_diffable_doc_ext(&f.ext))
                .take(DIFF_MAX_FILES_PER_SCAN)
            {
                let prev_size = prev_files
                    .get(&f.rel_path)
                    .map(|p| p.size_bytes)
                    .unwrap_or(f.size_bytes);
                let lines =
                    extract_text_lines_for_diff(Path::new(&f.abs_path), &f.ext, f.size_bytes);
                mod_extracted.push((f, lines, prev_size));
            }
            if !mod_extracted.is_empty()
                && let Ok(store) = watched_resilience_store().lock()
            {
                for (f, curr_lines, db_prev_size) in mod_extracted {
                    let (prev_lines, cached_prev_size) =
                        store.get_baseline(&folder.id, &f.rel_path);
                    let snippet = format_semantic_change_snippet(
                        prev_lines.as_deref(),
                        curr_lines.as_deref(),
                        cached_prev_size.unwrap_or(db_prev_size),
                        f.size_bytes,
                    );
                    change_diffs.insert(f.rel_path.clone(), snippet);
                    pending_baselines.push((f.rel_path.clone(), curr_lines, f.size_bytes));
                }
            }

            let (kg_nodes_updated, kg_edges_updated) = sync_incremental_kg(
                kb,
                &root_path_key,
                &root_name,
                &changed_refs,
                &change_diffs,
                &removed_paths,
                ts,
            )?;

            let mut fresh_parse_refs: Vec<&TrackedFileSnapshot> = Vec::new();
            let mut retry_parse_refs: Vec<&TrackedFileSnapshot> = Vec::new();
            let mut quarantined_rels: BTreeSet<String> = BTreeSet::new();
            let mut coalesced_save_storm_count: u32 = 0;
            let mut backed_off_count: u32 = 0;

            if folder.auto_parse_new && !changed_refs.is_empty() {
                let modified_set: BTreeSet<&str> =
                    modified_files.iter().map(|f| f.rel_path.as_str()).collect();
                if let Ok(mut store) = watched_resilience_store().lock() {
                    for &f in &changed_refs {
                        if !is_parse_eligible(f) {
                            continue;
                        }
                        let is_mod = modified_set.contains(f.rel_path.as_str());
                        match store.classify_candidate(
                            &folder.id,
                            &f.rel_path,
                            (f.size_bytes, f.mtime_ms),
                            is_mod,
                            ts,
                        ) {
                            CandidateDisposition::ReadyFresh => fresh_parse_refs.push(f),
                            CandidateDisposition::RetryDeprioritized => retry_parse_refs.push(f),
                            CandidateDisposition::SaveStormCoalesced => {
                                coalesced_save_storm_count += 1;
                            }
                            CandidateDisposition::BackedOff => {
                                backed_off_count += 1;
                            }
                            CandidateDisposition::Quarantined => {
                                quarantined_rels.insert(f.rel_path.clone());
                            }
                        }
                    }
                } else {
                    fresh_parse_refs.extend(changed_refs.iter().copied());
                }
            }

            // Always feed fresh healthy files strictly ahead of retrying locked files so
            // 64 locked/failing files can NEVER starve newly added healthy documents.
            let mut ordered_parse_refs: Vec<&TrackedFileSnapshot> =
                Vec::with_capacity(fresh_parse_refs.len() + retry_parse_refs.len());
            ordered_parse_refs.extend(fresh_parse_refs);
            ordered_parse_refs.extend(retry_parse_refs);

            let enqueue_outcome = if folder.auto_parse_new && !ordered_parse_refs.is_empty() {
                enqueuer(&ordered_parse_refs)
            } else {
                EnqueueOutcome::default()
            };
            let queued_for_parse = enqueue_outcome.queued_for_parse;

            if folder.auto_parse_new
                && (!enqueue_outcome.accepted_rel_paths.is_empty()
                    || !enqueue_outcome.failed_rel_paths.is_empty())
                && let Ok(mut store) = watched_resilience_store().lock()
            {
                let snap_by_rel: BTreeMap<&str, &TrackedFileSnapshot> = changed_refs
                    .iter()
                    .copied()
                    .map(|f| (f.rel_path.as_str(), f))
                    .collect();
                for rel in &enqueue_outcome.accepted_rel_paths {
                    if let Some(f) = snap_by_rel.get(rel.as_str()) {
                        store.record_accepted(&folder.id, rel, (f.size_bytes, f.mtime_ms));
                    }
                }
                for (rel, code) in &enqueue_outcome.failed_rel_paths {
                    if let Some(f) = snap_by_rel.get(rel.as_str())
                        && store.record_failure(
                            &folder.id,
                            rel,
                            (f.size_bytes, f.mtime_ms),
                            code,
                            ts,
                        )
                    {
                        quarantined_rels.insert(rel.clone());
                    }
                }
            }

            // Only commit `(size_bytes, mtime_ms)` into `kbg_watched_folder_files` for:
            // - any file when `auto_parse_new` is false;
            // - non-parse-eligible files (oversized / non-native ext / empty / non-parseable);
            // - parse-eligible files that were ACTUALLY accepted into `adopt_batch`;
            // - deterministically quarantined corrupt/repeatedly-failing fingerprints (auto-clears
            //   the instant the user repairs/modifies the file, changing `size_bytes` or `mtime_ms`).
            // Capped (>64 files / >64 MiB), save-storm-coalesced, or temporarily locked files stay
            // uncommitted so subsequent scans automatically pick them up once settled/unlocked!
            let committed_refs: Vec<&TrackedFileSnapshot> = changed_refs
                .iter()
                .copied()
                .filter(|f| {
                    !folder.auto_parse_new
                        || !is_parse_eligible(f)
                        || enqueue_outcome.accepted_rel_paths.contains(&f.rel_path)
                        || quarantined_rels.contains(&f.rel_path)
                })
                .collect();
            let quarantined_count = quarantined_rels.len() as u32;
            let deferred_parse_count =
                changed_refs.len().saturating_sub(committed_refs.len()) as u32;
            let committed_set: BTreeSet<&str> =
                committed_refs.iter().map(|f| f.rel_path.as_str()).collect();
            let committed_added = added_files
                .iter()
                .filter(|f| committed_set.contains(f.rel_path.as_str()))
                .count();

            let added_count = added_files.len() as u32;
            let modified_count = modified_files.len() as u32;
            let removed_count = removed_paths.len() as u32;
            let total_tracked =
                (prev_files.len().saturating_sub(removed_paths.len()) + committed_added) as u32;

            kb.commit_kbg_background(
                "watched_folder_scan",
                &(&folder.id, added_count, modified_count, removed_count),
                |tx| {
                    for rel in &removed_paths {
                        tx.execute(
                            "DELETE FROM kbg_watched_folder_files WHERE folder_id=?1 AND rel_path=?2",
                            rusqlite::params![folder.id, rel],
                        )?;
                    }
                    for f in &committed_refs {
                        tx.execute(
                            "INSERT INTO kbg_watched_folder_files(folder_id,rel_path,size_bytes,mtime_ms,category,project_title,updated_at)
                             VALUES(?1,?2,?3,?4,?5,?6,?7)
                             ON CONFLICT(folder_id,rel_path) DO UPDATE SET size_bytes=excluded.size_bytes,mtime_ms=excluded.mtime_ms,category=excluded.category,project_title=excluded.project_title,updated_at=excluded.updated_at",
                            rusqlite::params![
                                folder.id,
                                f.rel_path,
                                f.size_bytes as i64,
                                f.mtime_ms,
                                f.category,
                                f.project_title,
                                ts,
                            ],
                        )?;
                    }
                    tx.execute(
                        "UPDATE kbg_watched_folders SET name=?2,last_scan_ms=?3,last_added=?4,last_modified=?5,last_removed=?6,total_tracked_files=?7 WHERE id=?1",
                        rusqlite::params![
                            folder.id,
                            root_name,
                            ts,
                            i64::from(added_count),
                            i64::from(modified_count),
                            i64::from(removed_count),
                            i64::from(total_tracked),
                        ],
                    )?;
                    Ok(serde_json::json!({
                        "folder_id": folder.id,
                        "added": added_count,
                        "modified": modified_count,
                        "removed": removed_count,
                        "deferred_parse": deferred_parse_count,
                        "quarantined": quarantined_count,
                        "save_storm_coalesced": coalesced_save_storm_count,
                        "backed_off": backed_off_count,
                        "atomic_save_protected": atomic_save_protected,
                    }))
                },
            )?;

            // Advance in-memory diff baselines ONLY for files whose new `(size_bytes, mtime_ms)`
            // actually committed into `kbg_watched_folder_files` above.
            if !pending_baselines.is_empty()
                && let Ok(mut store) = watched_resilience_store().lock()
            {
                for (rel, lines, size_bytes) in pending_baselines {
                    if committed_set.contains(rel.as_str()) {
                        store.seed_baseline(&folder.id, &rel, lines, size_bytes);
                    }
                }
            }

            let summary = if added_count == 0 && modified_count == 0 && removed_count == 0 {
                if atomic_save_protected > 0 {
                    format!(
                        "目录「{}」无变更（已追踪 {} 份文件，{} 份正在保存中已暂缓移除）。",
                        root_name, total_tracked, atomic_save_protected
                    )
                } else {
                    format!(
                        "目录「{}」无变更（已追踪 {} 份文件）。",
                        root_name, total_tracked
                    )
                }
            } else {
                let mut parse_suffix = String::new();
                if queued_for_parse > 0 {
                    parse_suffix.push_str(&format!("，已入队解析 {} 份文档", queued_for_parse));
                }
                if coalesced_save_storm_count > 0 {
                    parse_suffix.push_str(&format!(
                        "，{} 份高频保存中的文档已自动防抖合并",
                        coalesced_save_storm_count
                    ));
                }
                if quarantined_count > 0 {
                    parse_suffix.push_str(&format!(
                        "，{} 份损坏或持续被占用的文件已暂缓解析（修复后将自动同步）",
                        quarantined_count
                    ));
                }
                let remaining_deferred =
                    deferred_parse_count.saturating_sub(coalesced_save_storm_count);
                if remaining_deferred > 0 {
                    parse_suffix.push_str(&format!(
                        "，另有 {} 份待下次扫描继续解析",
                        remaining_deferred
                    ));
                }
                format!(
                    "目录「{}」增量同步完成：新增 {}、修改 {}、移除 {}，更新 {} 个知识节点与 {} 条边{}。",
                    root_name,
                    added_count,
                    modified_count,
                    removed_count,
                    kg_nodes_updated,
                    kg_edges_updated,
                    parse_suffix,
                )
            };

            results.push(WatchedFolderScanSummary {
                folder_id: folder.id,
                name: root_name,
                path: folder.path,
                added: added_count,
                modified: modified_count,
                removed: removed_count,
                unchanged: unchanged_count,
                total_tracked_files: total_tracked,
                kg_nodes_updated,
                kg_edges_updated,
                queued_for_parse,
                scanned_at_ms: ts,
                added_paths: added_files
                    .iter()
                    .take(25)
                    .map(|f| f.rel_path.clone())
                    .collect(),
                modified_paths: modified_files
                    .iter()
                    .take(25)
                    .map(|f| f.rel_path.clone())
                    .collect(),
                removed_paths: removed_paths.iter().take(25).cloned().collect(),
                summary,
            });
        }

        Ok(DesktopView::WatchedFolderScanResult { results })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_desktop::{DesktopAction, DesktopCore, IpcRequest};

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
    }

    #[test]
    fn watched_folders_lifecycle_add_scan_unchanged_added_modified_removed_and_remove() {
        let _ = _assert_scanned_type(None);
        let watch_tmp = tempfile::tempdir().unwrap();
        let watch_root = watch_tmp.path().join("运营专项库");
        std::fs::create_dir_all(watch_root.join("调账专项")).unwrap();
        std::fs::create_dir_all(watch_root.join("__pycache__")).unwrap();
        std::fs::write(watch_root.join("调账专项\\初版方案.md"), "初版调账方案内容").unwrap();
        std::fs::write(watch_root.join("__pycache__\\junk.pyc"), b"\x00\x01").unwrap();

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        // 1. Add watched folder
        let DesktopView::WatchedFolders { folders } = ask(
            &root,
            DesktopAction::AddWatchedFolder {
                path: watch_root.to_string_lossy().into_owned(),
                auto_parse_new: Some(false),
                large_file_threshold_mb: Some(10),
            },
        )
        .unwrap()
        else {
            panic!("expected WatchedFolders");
        };
        assert_eq!(folders.len(), 1);
        let fid = folders[0].id.clone();
        assert_eq!(folders[0].total_tracked_files, 1);

        // 2. Scan immediately -> unchanged!
        let DesktopView::WatchedFolderScanResult { results: r1 } = ask(
            &root,
            DesktopAction::ScanWatchedFolder {
                id: Some(fid.clone()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(r1.len(), 1);
        assert_eq!(r1[0].added, 0);
        assert_eq!(r1[0].modified, 0);
        assert_eq!(r1[0].removed, 0);
        assert_eq!(r1[0].unchanged, 1);

        // 3. Add a new file + modify existing file
        std::fs::write(watch_root.join("调账专项\\二期评审.md"), "二期评审纪要").unwrap();
        std::fs::write(
            watch_root.join("调账专项\\初版方案.md"),
            "初版调账方案内容——已补充详细口径与数据验证",
        )
        .unwrap();
        let DesktopView::WatchedFolderScanResult { results: r2 } = ask(
            &root,
            DesktopAction::ScanWatchedFolder { id: None },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(r2[0].added, 1);
        assert_eq!(r2[0].modified, 1);
        assert_eq!(r2[0].removed, 0);
        assert_eq!(r2[0].total_tracked_files, 2);
        assert!(r2[0].kg_nodes_updated >= 2);
        assert!(r2[0].kg_edges_updated >= 2);

        let kb = root.kb_store_for_test();
        let nodes = kb.list_nodes(false).unwrap();
        assert!(nodes.iter().any(|n| n.title == "二期评审.md"));
        assert!(!nodes.iter().any(|n| n.title.ends_with(".pyc")));

        // 4. Delete one file on disk -> detected as removed
        std::fs::remove_file(watch_root.join("调账专项\\二期评审.md")).unwrap();
        let DesktopView::WatchedFolderScanResult { results: r3 } = ask(
            &root,
            DesktopAction::ScanWatchedFolder {
                id: Some(fid.clone()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(r3[0].removed, 1);
        assert_eq!(r3[0].total_tracked_files, 1);

        // 5. Remove watched folder -> tracking cleared, user file untouched!
        let DesktopView::WatchedFolders { folders: after } =
            ask(&root, DesktopAction::RemoveWatchedFolder { id: fid }).unwrap()
        else {
            panic!();
        };
        assert!(after.is_empty());
        assert!(
            watch_root.join("调账专项\\初版方案.md").is_file(),
            "removing a watched folder MUST NEVER delete user files"
        );
    }

    #[test]
    fn watched_folder_caps_at_64_files_and_rolls_remaining_into_second_scan_without_drop() {
        use std::os::windows::fs::OpenOptionsExt;

        let watch_tmp = tempfile::tempdir().unwrap();
        let watch_root = watch_tmp.path().join("批量监听目录");
        let sub_dir = watch_root.join("项目资料");
        std::fs::create_dir_all(&sub_dir).unwrap();

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        // Add empty watched folder with `auto_parse_new = true`.
        let DesktopView::WatchedFolders { folders } = ask(
            &root,
            DesktopAction::AddWatchedFolder {
                path: watch_root.to_string_lossy().into_owned(),
                auto_parse_new: Some(true),
                large_file_threshold_mb: Some(10),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        let fid = folders[0].id.clone();

        // Drop 70 distinct parseable markdown files (> WATCHED_PARSE_MAX_FILES = 64).
        for i in 0..70 {
            std::fs::write(
                sub_dir.join(format!("note_{i:03}.md")),
                format!("第 {i:03} 份监听增量文档正文内容"),
            )
            .unwrap();
        }

        // Helper mimicking production `enqueue_new_parseable_docs` using the REAL
        // `select_parse_candidates` + `freeze_parse_candidates` path.
        let freeze_and_accept = |candidates: &[&TrackedFileSnapshot]| -> EnqueueOutcome {
            let selected = select_parse_candidates(candidates);
            if selected.is_empty() {
                return EnqueueOutcome::default();
            }
            let Ok((frozen, accepted_rel_paths, failed_rel_paths)) =
                freeze_parse_candidates(&selected)
            else {
                return EnqueueOutcome::default();
            };
            EnqueueOutcome {
                queued_for_parse: frozen.preview.files.len() as u32,
                accepted_rel_paths,
                failed_rel_paths,
            }
        };

        // Scan 1: capped at 64 files; remaining 6 MUST stay uncommitted!
        let DesktopView::WatchedFolderScanResult { results: s1 } = root
            .scan_watched_folder_with_enqueuer(Some(&fid), freeze_and_accept)
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(s1[0].added, 70);
        assert_eq!(s1[0].queued_for_parse, 64);
        assert_eq!(s1[0].total_tracked_files, 64);
        assert!(
            s1[0].summary.contains("另有 6 份待下次扫描继续解析"),
            "summary should note 6 deferred files: {}",
            s1[0].summary
        );

        // Scan 2: automatically picks up files #65..#70 without permanently skipping them!
        let DesktopView::WatchedFolderScanResult { results: s2 } = root
            .scan_watched_folder_with_enqueuer(Some(&fid), freeze_and_accept)
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(s2[0].unchanged, 64);
        assert_eq!(s2[0].added, 6);
        assert_eq!(s2[0].queued_for_parse, 6);
        assert_eq!(s2[0].total_tracked_files, 70);

        // Scan 3: all 70 files are now cleanly committed and unchanged!
        let DesktopView::WatchedFolderScanResult { results: s3 } = root
            .scan_watched_folder_with_enqueuer(Some(&fid), freeze_and_accept)
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(s3[0].added, 0);
        assert_eq!(s3[0].modified, 0);
        assert_eq!(s3[0].unchanged, 70);
        assert_eq!(s3[0].total_tracked_files, 70);

        // Locked-file & busy-failure retry check:
        let locked_path = sub_dir.join("locked_doc.md");
        let ok_path = sub_dir.join("unlocked_doc.md");
        std::fs::write(&locked_path, "被占用待解锁文档内容").unwrap();
        std::fs::write(&ok_path, "可直接解析文档内容").unwrap();

        // Hold an exclusive lock on `locked_doc.md` so `SelectedImport::open_within` fails for it.
        let lock_guard = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&locked_path)
            .unwrap();
        let DesktopView::WatchedFolderScanResult { results: s4 } = root
            .scan_watched_folder_with_enqueuer(Some(&fid), freeze_and_accept)
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(s4[0].added, 2);
        assert_eq!(s4[0].queued_for_parse, 1);
        assert_eq!(s4[0].total_tracked_files, 71);
        drop(lock_guard);

        // Simulate busy/failed adopt_batch (returns empty EnqueueOutcome): locked_doc must STAY uncommitted.
        let DesktopView::WatchedFolderScanResult { results: s5 } = root
            .scan_watched_folder_with_enqueuer(Some(&fid), |_| EnqueueOutcome::default())
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(s5[0].added, 1);
        assert_eq!(s5[0].queued_for_parse, 0);
        assert_eq!(s5[0].total_tracked_files, 71);

        // Once idle & unlocked, Scan 6 picks up and commits `locked_doc.md`!
        let DesktopView::WatchedFolderScanResult { results: s6 } = root
            .scan_watched_folder_with_enqueuer(Some(&fid), freeze_and_accept)
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(s6[0].added, 1);
        assert_eq!(s6[0].queued_for_parse, 1);
        assert_eq!(s6[0].total_tracked_files, 72);
    }

    #[test]
    fn watched_folder_scan_continues_healthy_folder_when_another_folder_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let missing_dir = tmp.path().join("待拔出移动盘目录");
        let healthy_dir = tmp.path().join("正常本地项目库");
        std::fs::create_dir_all(missing_dir.join("专项A")).unwrap();
        std::fs::create_dir_all(healthy_dir.join("专项B")).unwrap();
        std::fs::write(missing_dir.join("专项A\\旧文档.md"), "旧文档内容").unwrap();
        std::fs::write(healthy_dir.join("专项B\\基线文档.md"), "基线文档内容").unwrap();

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        for p in [&missing_dir, &healthy_dir] {
            ask(
                &root,
                DesktopAction::AddWatchedFolder {
                    path: p.to_string_lossy().into_owned(),
                    auto_parse_new: Some(false),
                    large_file_threshold_mb: Some(10),
                },
            )
            .unwrap();
        }

        // Remove the first directory (simulating unplugged drive or deleted folder)
        // and add a new document to the healthy second folder.
        std::fs::remove_dir_all(&missing_dir).unwrap();
        std::fs::write(healthy_dir.join("专项B\\新增纪要.md"), "新增健康目录文档").unwrap();

        let DesktopView::WatchedFolderScanResult { results } = ask(
            &root,
            DesktopAction::ScanWatchedFolder { id: None },
        )
        .unwrap()
        else {
            panic!("expected WatchedFolderScanResult even when one folder is missing");
        };
        assert_eq!(results.len(), 2);

        let missing_res = results
            .iter()
            .find(|r| r.name == "待拔出移动盘目录")
            .expect("missing folder should still report a calm per-folder summary");
        assert!(
            missing_res.summary.contains("暂不可访问"),
            "missing folder summary should calmly note unavailability: {}",
            missing_res.summary
        );
        assert_eq!(missing_res.added, 0);

        let healthy_res = results
            .iter()
            .find(|r| r.name == "正常本地项目库")
            .expect("healthy folder must still be scanned");
        assert_eq!(healthy_res.added, 1);
        assert_eq!(healthy_res.total_tracked_files, 2);

        let kb = root.kb_store_for_test();
        let nodes = kb.list_nodes(false).unwrap();
        assert!(
            nodes.iter().any(|n| n.title == "新增纪要.md"),
            "healthy folder incremental KG update must succeed despite missing sibling folder"
        );
    }

    #[test]
    fn phase2_watched_folder_sync_weaves_file_date_anchored_timeline_entries_and_soft_deletes_on_remove() {
        let workspace = tempfile::tempdir().unwrap();
        let root_folder = workspace.path().join("实时项目监听库");
        let proj_dir = root_folder.join("织记V2发布专项");
        std::fs::create_dir_all(&proj_dir).unwrap();

        let recent_doc = proj_dir.join("今日迭代方案.md");
        std::fs::write(&recent_doc, "今日迭代最新进展与风险排查").unwrap();

        let hist_doc = proj_dir.join("2026年3月架构初稿.md");
        std::fs::write(&hist_doc, "2026年3月历史架构方案初稿").unwrap();
        // Set historical mtime to 2026-03-15T10:00:00+08:00 (strict ADR-003 file-date fidelity).
        let march_ms = chrono::DateTime::parse_from_rfc3339("2026-03-15T10:00:00+08:00")
            .unwrap()
            .timestamp_millis();
        let march_time =
            std::time::UNIX_EPOCH + std::time::Duration::from_millis(march_ms as u64);
        std::fs::File::options()
            .write(true)
            .open(&hist_doc)
            .unwrap()
            .set_modified(march_time)
            .unwrap();

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();
        ask(
            &root,
            DesktopAction::AddWatchedFolder {
                path: root_folder.to_string_lossy().into_owned(),
                auto_parse_new: Some(false),
                large_file_threshold_mb: Some(10),
            },
        )
        .unwrap();

        let kb = root.kb_store_for_test();
        let entries = kb.list_timeline_entries(false).unwrap();
        let recent_tl = entries
            .iter()
            .find(|e| e.title.contains("今日迭代方案.md"))
            .expect("watched recent file must weave into timeline");
        assert_eq!(recent_tl.source_type, "import");
        assert_eq!(recent_tl.entry_type, "document");
        assert!(recent_tl.dedupe_key.as_deref().unwrap_or("").starts_with("wf-file:"));

        let hist_tl = entries
            .iter()
            .find(|e| e.title.contains("2026年3月架构初稿.md"))
            .expect("watched historical file must weave into timeline");
        assert_eq!(
            hist_tl.occurred_date, "2026-03-15",
            "ADR-003: historical watched file MUST anchor to its real file date, never Today!"
        );
        assert!(hist_tl.tags.iter().any(|t| t == "历史阶段资料"));

        // Modify recent file & re-scan: must update existing timeline entry idempotently (same EntityId!).
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(&recent_doc, "今日迭代最新进展与风险排查 — 第二版补充更多内容").unwrap();
        ask(&root, DesktopAction::ScanWatchedFolder { id: None }).unwrap();
        let entries_after_mod = kb.list_timeline_entries(false).unwrap();
        let matching_recent: Vec<_> = entries_after_mod
            .iter()
            .filter(|e| e.title.contains("今日迭代方案.md"))
            .collect();
        assert_eq!(matching_recent.len(), 1, "re-scan must NOT duplicate timeline entries");
        assert_eq!(
            matching_recent[0].id, recent_tl.id,
            "re-scan must preserve existing timeline EntityId on dedupe_key match"
        );

        // Remove historical file & re-scan: must soft-delete its timeline entry cleanly.
        std::fs::remove_file(&hist_doc).unwrap();
        ask(&root, DesktopAction::ScanWatchedFolder { id: None }).unwrap();
        let active_after_del = kb.list_timeline_entries(false).unwrap();
        assert!(
            !active_after_del.iter().any(|e| e.id == hist_tl.id),
            "removed watched file's timeline entry must be soft-deleted"
        );
        assert!(
            active_after_del.iter().any(|e| e.id == recent_tl.id),
            "untouched watched file's timeline entry must remain active"
        );
    }

    #[test]
    fn phase3_office_temp_quarantine_save_storm_coalescing_atomic_vanish_and_corrupt_isolation() {
        let workspace = tempfile::tempdir().unwrap();
        let watch_root = workspace.path().join("高强度办公监听目录");
        let proj_dir = watch_root.join("财务预算专项");
        std::fs::create_dir_all(&proj_dir).unwrap();

        // 1. Seed legitimate docs + every noisy Office/WPS/editor/browser temp artifact.
        let office_doc = proj_dir.join("Q4预算评审报告.docx");
        let md_doc = proj_dir.join("高频编辑方案.md");
        std::fs::write(&office_doc, b"PK\x03\x04valid-docx-placeholder-v1").unwrap();
        std::fs::write(&md_doc, "第一版方案正文内容").unwrap();
        for junk in [
            "~$预算评审报告.docx",
            "~WRL0001.tmp",
            "~draft_copy.docx",
            ".#高频编辑方案.md",
            "#高频编辑方案.md#",
            "高频编辑方案.md~",
            ".~lock.Q4预算评审报告.docx#",
            "高频编辑方案.md.swp",
            "报表下载.pdf.crdownload",
            "报表下载.pdf.part",
            "备份副本.wbk",
            "自动恢复.asd",
            "表格备份.xlk",
            ".syncthing.Q4预算评审报告.docx.tmp",
        ] {
            std::fs::write(proj_dir.join(junk), b"transient-noise-bytes").unwrap();
        }

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        let DesktopView::WatchedFolders { folders } = ask(
            &root,
            DesktopAction::AddWatchedFolder {
                path: watch_root.to_string_lossy().into_owned(),
                auto_parse_new: Some(true),
                large_file_threshold_mb: Some(10),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        let fid = folders[0].id.clone();
        assert_eq!(
            folders[0].total_tracked_files, 2,
            "ONLY the 2 legitimate docs may be tracked; all 14 Office/editor/browser temp files must be quarantined"
        );
        let kb = root.kb_store_for_test();
        let init_nodes = kb.list_nodes(false).unwrap();
        assert!(init_nodes.iter().any(|n| n.title == "Q4预算评审报告.docx"));
        assert!(init_nodes.iter().any(|n| n.title == "高频编辑方案.md"));
        assert!(!init_nodes.iter().any(|n| {
            n.title.starts_with("~$")
                || n.title.starts_with(".#")
                || n.title.starts_with('~')
                || n.title.ends_with('~')
                || n.title.ends_with(".swp")
                || n.title.ends_with(".crdownload")
                || n.title.ends_with(".part")
        }));

        // 2. Office atomic-save vanish guard: remove `Q4预算评审报告.docx` while Word's
        //    2-char-truncated `~$预算评审报告.docx` lock sibling is still present!
        std::fs::remove_file(&office_doc).unwrap();
        let mut t_ms = now_ms();
        let DesktopView::WatchedFolderScanResult { results: vanish_res } = root
            .scan_watched_folder_with_enqueuer_at(Some(&fid), Some(t_ms), |_| {
                EnqueueOutcome::default()
            })
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(
            vanish_res[0].removed, 0,
            "atomic-save vanish while ~$ sibling exists must NOT soft-delete the document!"
        );
        assert!(
            vanish_res[0].summary.contains("正在保存中已暂缓移除"),
            "summary should calmly note protected atomic save: {}",
            vanish_res[0].summary
        );
        assert!(
            kb.list_nodes(false)
                .unwrap()
                .iter()
                .any(|n| n.title == "Q4预算评审报告.docx"),
            "protected doc KG node must survive transient atomic-save gap"
        );
        // Restore doc (atomic rename finished) & clean up lock files -> stays healthy!
        std::fs::write(&office_doc, b"PK\x03\x04valid-docx-placeholder-v2").unwrap();
        for lock_f in [
            "~$预算评审报告.docx",
            "~WRL0001.tmp",
            ".~lock.Q4预算评审报告.docx#",
        ] {
            let _ = std::fs::remove_file(proj_dir.join(lock_f));
        }

        // 3. Editor 100-save storm coalescing: 100 rapid saves within 2s must NOT enqueue 100 parses!
        let mut storm_enqueues = 0u32;
        let accept_all_enqueuer = |candidates: &[&TrackedFileSnapshot]| -> EnqueueOutcome {
            let mut accepted = BTreeSet::new();
            for f in candidates {
                accepted.insert(f.rel_path.clone());
            }
            EnqueueOutcome {
                queued_for_parse: accepted.len() as u32,
                accepted_rel_paths: accepted,
                failed_rel_paths: BTreeMap::new(),
            }
        };
        for i in 1..=100usize {
            t_ms += 20;
            std::fs::write(
                &md_doc,
                format!("高频保存第 {i:03} 次版本正文 {}", "x".repeat(i)),
            )
            .unwrap();
            let DesktopView::WatchedFolderScanResult { results } = root
                .scan_watched_folder_with_enqueuer_at(Some(&fid), Some(t_ms), |cands| {
                    let out = accept_all_enqueuer(cands);
                    storm_enqueues += out.queued_for_parse;
                    out
                })
                .unwrap()
            else {
                panic!();
            };
            if i == 100 {
                assert!(
                    results[0].summary.contains("高频保存中的文档已自动防抖合并"),
                    "burst summary should report save-storm coalescing: {}",
                    results[0].summary
                );
            }
        }
        assert!(
            storm_enqueues <= 3,
            "100 rapid saves in 2s must coalesce to <= 3 parses (got {storm_enqueues})"
        );
        // Once quiet for > SAVE_STORM_COOLDOWN_MS (15s), ONE final settled parse enqueues!
        t_ms += SAVE_STORM_COOLDOWN_MS + 1_000;
        let mut settled_enqueues = 0u32;
        let _ = root
            .scan_watched_folder_with_enqueuer_at(Some(&fid), Some(t_ms), |cands| {
                let out = accept_all_enqueuer(cands);
                settled_enqueues += out.queued_for_parse;
                out
            })
            .unwrap();
        assert_eq!(
            settled_enqueues, 1,
            "settled final version after save storm must enqueue exactly once"
        );

        // 4. 64-slot corrupt/locked starvation prevention + deterministic quarantine + repair recovery!
        let stress_dir = watch_root.join("批量损坏隔离测试");
        std::fs::create_dir_all(&stress_dir).unwrap();
        for i in 0..64 {
            std::fs::write(
                stress_dir.join(format!("aa_locked_{i:02}.md")),
                format!("持续被占用或损坏的文件 {i:02}"),
            )
            .unwrap();
        }
        // Verify deterministic invalid/corrupt files (`import_selection_invalid`) quarantine
        // immediately on failure #1 so they never loop infinitely.
        std::fs::write(stress_dir.join("aa_corrupt_immediate.md"), "损坏格式测试文件").unwrap();
        let simulated_lock_enqueuer = |candidates: &[&TrackedFileSnapshot]| -> EnqueueOutcome {
            let selected = select_parse_candidates(candidates);
            let mut accepted = BTreeSet::new();
            let mut failed = BTreeMap::new();
            for f in &selected {
                if f.file_name == "aa_corrupt_immediate.md" {
                    failed.insert(f.rel_path.clone(), "import_selection_invalid".into());
                } else if f.file_name.starts_with("aa_locked_") {
                    failed.insert(f.rel_path.clone(), "import_selection_unavailable".into());
                } else {
                    accepted.insert(f.rel_path.clone());
                }
            }
            EnqueueOutcome {
                queued_for_parse: accepted.len() as u32,
                accepted_rel_paths: accepted,
                failed_rel_paths: failed,
            }
        };

        // Scan A (failure #1: `aa_corrupt_immediate.md` quarantines immediately; 63 `aa_locked_*`
        // enter 0ms deprioritized retry, 1 `aa_locked_*` deferred by 64-file cap).
        t_ms += 1_000;
        let DesktopView::WatchedFolderScanResult { results: ra } = root
            .scan_watched_folder_with_enqueuer_at(Some(&fid), Some(t_ms), simulated_lock_enqueuer)
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(ra[0].queued_for_parse, 0);
        assert!(
            ra[0].summary.contains("1 份损坏或持续被占用的文件已暂缓解析"),
            "deterministic invalid file must quarantine immediately on failure #1: {}",
            ra[0].summary
        );

        // Now add 6 healthy files whose names sort AFTER `aa_locked_*` (`zz_healthy_*`)!
        // Because failed locked files are deprioritized behind fresh healthy files, ALL 6
        // healthy files MUST parse immediately on Scan B (zero 64-slot starvation!).
        for i in 0..6 {
            std::fs::write(
                stress_dir.join(format!("zz_healthy_{i:02}.md")),
                format!("健康新文档正文内容 {i:02}"),
            )
            .unwrap();
        }
        t_ms += 1_000;
        let DesktopView::WatchedFolderScanResult { results: rb } = root
            .scan_watched_folder_with_enqueuer_at(Some(&fid), Some(t_ms), simulated_lock_enqueuer)
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(
            rb[0].queued_for_parse, 6,
            "64 locked files MUST NOT starve 6 healthy new files!"
        );

        // Verify transient locks walk the FULL exponential backoff ladder
        // (`0s -> 15s -> 45s -> 180s -> 600s` before quarantine on failure #6):
        // After only 20s (when a user finishes viewing an Office doc without editing),
        // locked files are NOT prematurely quarantined — unlocking `aa_locked_01.md` parses cleanly!
        t_ms += 20_000;
        let unlock_one_enqueuer = |candidates: &[&TrackedFileSnapshot]| -> EnqueueOutcome {
            let selected = select_parse_candidates(candidates);
            let mut accepted = BTreeSet::new();
            let mut failed = BTreeMap::new();
            for f in &selected {
                if f.file_name == "aa_locked_01.md" {
                    accepted.insert(f.rel_path.clone());
                } else if f.file_name.starts_with("aa_locked_") {
                    failed.insert(f.rel_path.clone(), "import_selection_unavailable".into());
                } else {
                    accepted.insert(f.rel_path.clone());
                }
            }
            EnqueueOutcome {
                queued_for_parse: accepted.len() as u32,
                accepted_rel_paths: accepted,
                failed_rel_paths: failed,
            }
        };
        let DesktopView::WatchedFolderScanResult { results: r_unlock } = root
            .scan_watched_folder_with_enqueuer_at(Some(&fid), Some(t_ms), unlock_one_enqueuer)
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(
            r_unlock[0].queued_for_parse, 1,
            "file unlocked after 20s must NOT be prematurely quarantined and must parse cleanly"
        );
        // Verify backoff gate is actively enforced (10s later is still inside 45s backoff -> 0 attempts).
        t_ms += 10_000;
        let mut attempted_during_backoff = 0usize;
        let _ = root
            .scan_watched_folder_with_enqueuer_at(Some(&fid), Some(t_ms), |cands| {
                attempted_during_backoff += cands.len();
                simulated_lock_enqueuer(cands)
            })
            .unwrap();
        assert!(
            attempted_during_backoff <= 6,
            "files in 45s backoff must be skipped without thrashing (got {attempted_during_backoff})"
        );

        // Walk the remaining backoff steps (`45s -> 180s -> 600s`) until failure #6 quarantines all
        // still-permanently-locked files cleanly!
        let mut saw_quarantine_summary = false;
        for step_ms in [50_000i64, 190_000, 610_000, 610_000, 610_000] {
            t_ms += step_ms;
            let DesktopView::WatchedFolderScanResult { results: r_step } = root
                .scan_watched_folder_with_enqueuer_at(Some(&fid), Some(t_ms), simulated_lock_enqueuer)
                .unwrap()
            else {
                panic!();
            };
            if r_step[0]
                .summary
                .contains("损坏或持续被占用的文件已暂缓解析")
            {
                saw_quarantine_summary = true;
            }
        }
        assert!(
            saw_quarantine_summary,
            "walking the full transient backoff ladder to failure #6 must quarantine permanently locked files"
        );

        // Next scan: ZERO churn, ZERO infinite retries (`added == 0, modified == 0`)!
        t_ms += 1_000;
        let DesktopView::WatchedFolderScanResult { results: rd } = root
            .scan_watched_folder_with_enqueuer_at(Some(&fid), Some(t_ms), accept_all_enqueuer)
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(rd[0].added, 0);
        assert_eq!(rd[0].modified, 0);

        // Repair one quarantined file (content/size changes) -> quarantine auto-clears & parses!
        std::fs::write(
            stress_dir.join("aa_locked_00.md"),
            "已修复并解除占用的完整健康文档正文内容！",
        )
        .unwrap();
        t_ms += 1_000;
        let DesktopView::WatchedFolderScanResult { results: re } = root
            .scan_watched_folder_with_enqueuer_at(Some(&fid), Some(t_ms), accept_all_enqueuer)
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(re[0].modified, 1);
        assert_eq!(
            re[0].queued_for_parse, 1,
            "repairing a quarantined file must automatically clear quarantine and parse it"
        );
    }

    fn build_stored_docx_bytes(document_xml: &str) -> Vec<u8> {
        let name = b"word/document.xml";
        let plain = document_xml.as_bytes();
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in plain {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        crc = !crc;
        let mut out = Vec::new();
        // Local file header (Stored method=0)
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(plain.len() as u32).to_le_bytes());
        out.extend_from_slice(&(plain.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(plain);
        let cd_offset = out.len() as u32;
        // Central directory header
        let mut cd = Vec::new();
        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(plain.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(plain.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(name);
        out.extend_from_slice(&cd);
        // End of central directory
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn build_minimal_text_pdf_bytes(title: &str, lines: &[&str]) -> Vec<u8> {
        let mut content = String::from("BT /F1 12 Tf\n");
        for line in lines {
            content.push_str(&format!("({line}) Tj T*\n"));
        }
        content.push_str("ET\n");
        format!(
            "%PDF-1.4\n1 0 obj << /Title ({title}) >> endobj\n2 0 obj << /Length {} >>\nstream\n{}endstream\nendobj\n%%EOF\n",
            content.len(),
            content
        )
        .into_bytes()
    }

    #[test]
    fn phase4_watched_folder_smart_change_diff_summary_for_md_docx_and_pdf_preserves_adr003_and_idempotency() {
        let workspace = tempfile::tempdir().unwrap();
        let watch_root = workspace.path().join("智能变更摘要目录");
        let proj_dir = watch_root.join("年度规划专项");
        std::fs::create_dir_all(&proj_dir).unwrap();

        let md_path = proj_dir.join("2026年3月架构方案.md");
        let docx_path = proj_dir.join("季度评审纪要.docx");
        let pdf_path = proj_dir.join("发布清单.pdf");
        let scanned_pdf_path = proj_dir.join("扫描件回执.pdf");

        let set_hist_mtime = |path: &Path, rfc3339: &str| {
            let ms = chrono::DateTime::parse_from_rfc3339(rfc3339)
                .unwrap()
                .timestamp_millis();
            let t = std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms as u64);
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(t)
                .unwrap();
        };

        std::fs::write(
            &md_path,
            "# 架构方案\n常规背景描述\n旧方案：采用单节点同步\n",
        )
        .unwrap();
        set_hist_mtime(&md_path, "2026-03-18T09:30:00+08:00");

        std::fs::write(
            &docx_path,
            build_stored_docx_bytes(
                "<w:document><w:body><w:p><w:r><w:t>季度评审初版纪要</w:t></w:r></w:p><w:p><w:r><w:t>旧待办：确认测试环境</w:t></w:r></w:p></w:body></w:document>",
            ),
        )
        .unwrap();
        std::fs::write(
            &pdf_path,
            build_minimal_text_pdf_bytes("Release Checklist v1", &["Milestone Alpha Draft", "Owner: Core Team"]),
        )
        .unwrap();
        std::fs::write(
            &scanned_pdf_path,
            b"%PDF-1.4\n1 0 obj << /Length 12 >>\nstream\n\xFF\xD8\xFF\xE0\x00\x10JFIF\x00\x01\nendstream\nendobj\n%%EOF\n",
        )
        .unwrap();

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        let DesktopView::WatchedFolders { folders } = ask(
            &root,
            DesktopAction::AddWatchedFolder {
                path: watch_root.to_string_lossy().into_owned(),
                auto_parse_new: Some(false),
                large_file_threshold_mb: Some(10),
            },
        )
        .unwrap() else {
            panic!();
        };
        let fid = folders[0].id.clone();

        let kb = root.kb_store_for_test();
        let initial_entries = kb.list_timeline_entries(false).unwrap();
        let md_init = initial_entries
            .iter()
            .find(|e| e.title.contains("2026年3月架构方案.md"))
            .expect("md timeline entry");
        let docx_init = initial_entries
            .iter()
            .find(|e| e.title.contains("季度评审纪要.docx"))
            .expect("docx timeline entry");
        let pdf_init = initial_entries
            .iter()
            .find(|e| e.title.contains("发布清单.pdf"))
            .expect("pdf timeline entry");
        assert_eq!(md_init.occurred_date, "2026-03-18");

        // Modify all 4 files (preserving historical mtime on the March MD file!).
        std::fs::write(
            &md_path,
            "# 架构方案\n常规背景描述\n## 决策结论：预算调增至 120 万元并切换为流式校验\n待办：本周五前完成全量压测验收\n",
        )
        .unwrap();
        set_hist_mtime(&md_path, "2026-03-18T14:20:00+08:00");

        std::fs::write(
            &docx_path,
            build_stored_docx_bytes(
                "<w:document><w:body><w:p><w:r><w:t>季度评审初版纪要</w:t></w:r></w:p><w:p><w:r><w:t>决策更新：通过 Q4 发布方案 &amp; 启动灰度验收</w:t></w:r></w:p></w:body></w:document>",
            ),
        )
        .unwrap();
        std::fs::write(
            &pdf_path,
            build_minimal_text_pdf_bytes(
                "Release Checklist v2",
                &["Milestone Alpha Shipped", "Decision: Zero Critical Bugs", "Owner: Core Team"],
            ),
        )
        .unwrap();
        std::fs::write(
            &scanned_pdf_path,
            b"%PDF-1.4\n1 0 obj << /Length 28 >>\nstream\n\xFF\xD8\xFF\xE0\x00\x10JFIF\x00\x01\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0A\x0B\x0C\x0D\x0E\x0F\x10\nendstream\nendobj\n%%EOF\n",
        )
        .unwrap();

        let DesktopView::WatchedFolderScanResult { results } = ask(
            &root,
            DesktopAction::ScanWatchedFolder {
                id: Some(fid.clone()),
            },
        )
        .unwrap() else {
            panic!();
        };
        assert_eq!(results[0].modified, 4);

        let after = kb.list_timeline_entries(false).unwrap();

        // 1. Markdown: exact semantic diff + ADR-003 historical date preserved + same EntityId!
        let md_after: Vec<_> = after
            .iter()
            .filter(|e| e.title.contains("2026年3月架构方案.md"))
            .collect();
        assert_eq!(md_after.len(), 1);
        assert_eq!(md_after[0].id, md_init.id, "must preserve existing timeline EntityId");
        assert_eq!(
            md_after[0].occurred_date, "2026-03-18",
            "ADR-003: modified historical file MUST stay anchored to its real mtime date!"
        );
        assert!(
            md_after[0].body.contains("变更摘要（新增 2 处，移除 1 处）"),
            "expected semantic diff header on md timeline entry, got: {}",
            md_after[0].body
        );
        assert!(
            md_after[0].body.contains("决策结论：预算调增至 120 万元"),
            "expected salient added heading/decision in md diff, got: {}",
            md_after[0].body
        );
        assert!(
            md_after[0].body.contains("旧方案：采用单节点同步"),
            "expected removed clause in md diff, got: {}",
            md_after[0].body
        );

        // 2. DOCX: XML paragraphs extracted cleanly with entity decoding (`&amp;` -> `&`) + same EntityId!
        let docx_after = after
            .iter()
            .find(|e| e.title.contains("季度评审纪要.docx"))
            .unwrap();
        assert_eq!(docx_after.id, docx_init.id);
        assert!(
            docx_after.body.contains("变更摘要（新增 1 处，移除 1 处）"),
            "expected exact docx diff header, got: {}",
            docx_after.body
        );
        assert!(
            docx_after.body.contains("通过 Q4 发布方案 & 启动灰度验收"),
            "expected XML-decoded added paragraph in docx diff, got: {}",
            docx_after.body
        );

        // 3. Text PDF: BT..ET text extracted cleanly + same EntityId!
        let pdf_after = after
            .iter()
            .find(|e| e.title.contains("发布清单.pdf"))
            .unwrap();
        assert_eq!(pdf_after.id, pdf_init.id);
        assert!(
            pdf_after.body.contains("变更摘要"),
            "expected diff snippet on text pdf, got: {}",
            pdf_after.body
        );
        assert!(
            pdf_after.body.contains("Milestone Alpha Shipped")
                || pdf_after.body.contains("Decision: Zero Critical Bugs"),
            "expected extracted pdf text diff, got: {}",
            pdf_after.body
        );

        // 4. Scanned/image-only PDF: calm size-delta fallback with ZERO binary garbage!
        let scanned_after = after
            .iter()
            .find(|e| e.title.contains("扫描件回执.pdf"))
            .unwrap();
        assert!(
            scanned_after.body.contains("变更摘要：文档已更新（大小变化 +"),
            "scanned pdf should fall back calmly to size delta, got: {}",
            scanned_after.body
        );
        assert!(
            !scanned_after.body.contains("JFIF"),
            "scanned pdf fallback must never leak raw binary headers"
        );

        // 5. Cold-restart fallback (clear in-memory resilience cache) + 10 repeated edits:
        //    must stay cleanly bounded (`<= TIMELINE_BODY_MAX_CHARS`) and preserve EntityId!
        if let Ok(mut store) = watched_resilience_store().lock() {
            store.remove_folder(&fid);
        }
        for round in 1..=10usize {
            std::fs::write(
                &md_path,
                format!("# 架构方案\n## 第 {round} 次修订结论：新增里程碑验证项 {}\n", "要点".repeat(round)),
            )
            .unwrap();
            set_hist_mtime(
                &md_path,
                &format!("2026-03-18T15:{:02}:00+08:00", round),
            );
            ask(
                &root,
                DesktopAction::ScanWatchedFolder {
                    id: Some(fid.clone()),
                },
            )
            .unwrap();
        }
        let final_md = kb
            .list_timeline_entries(false)
            .unwrap()
            .into_iter()
            .find(|e| e.title.contains("2026年3月架构方案.md"))
            .unwrap();
        assert_eq!(final_md.id, md_init.id);
        assert_eq!(final_md.occurred_date, "2026-03-18");
        assert!(
            final_md.body.chars().count() <= TIMELINE_BODY_MAX_CHARS,
            "repeated edits must keep timeline body cleanly bounded (len={})",
            final_md.body.chars().count()
        );
        assert!(final_md.body.contains("第 10 次修订结论"));

        // 6. Deferred / save-storm (`auto_parse_new = true`) commit fidelity:
        //    When Scan 1 defers a modified doc (uncommitted), baseline MUST NOT advance yet,
        //    so Scan 2 (when settled & committed with NO new edit) still preserves the real
        //    `v1 -> v2` semantic diff instead of overwriting it with "未检测到新增或删除"!
        let defer_root = workspace.path().join("延后提交变更摘要目录");
        let defer_proj = defer_root.join("延后专项");
        std::fs::create_dir_all(&defer_proj).unwrap();
        let defer_doc = defer_proj.join("延后结算方案.md");
        std::fs::write(&defer_doc, "# 延后结算\n旧条款：采用人工对账\n").unwrap();
        let DesktopView::WatchedFolders { folders: f_after } = ask(
            &root,
            DesktopAction::AddWatchedFolder {
                path: defer_root.to_string_lossy().into_owned(),
                auto_parse_new: Some(true),
                large_file_threshold_mb: Some(10),
            },
        )
        .unwrap() else {
            panic!();
        };
        let defer_fid = f_after
            .iter()
            .find(|f| f.name == "延后提交变更摘要目录")
            .unwrap()
            .id
            .clone();

        // Edit v1 -> v2, then Scan 1 defers (simulating save-storm / 64-file cap / busy enqueue).
        std::fs::write(
            &defer_doc,
            "# 延后结算\n决策升级：改为自动对账并降低风险 40%\n",
        )
        .unwrap();
        let DesktopView::WatchedFolderScanResult { results: d1 } = root
            .scan_watched_folder_with_enqueuer(Some(&defer_fid), |_| EnqueueOutcome::default())
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(d1[0].modified, 1);
        assert_eq!(d1[0].queued_for_parse, 0);

        // Scan 2 (no further edit): enqueuer accepts & commits -> MUST keep real `v1 -> v2` diff!
        let DesktopView::WatchedFolderScanResult { results: d2 } = root
            .scan_watched_folder_with_enqueuer(Some(&defer_fid), |cands| {
                let accepted: BTreeSet<String> = cands.iter().map(|f| f.rel_path.clone()).collect();
                EnqueueOutcome {
                    queued_for_parse: accepted.len() as u32,
                    accepted_rel_paths: accepted,
                    failed_rel_paths: BTreeMap::new(),
                }
            })
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(d2[0].modified, 1);
        assert_eq!(d2[0].queued_for_parse, 1);

        let settled_entry = kb
            .list_timeline_entries(false)
            .unwrap()
            .into_iter()
            .find(|e| e.title.contains("延后结算方案.md"))
            .expect("settled deferred entry");
        assert!(
            settled_entry.body.contains("变更摘要（新增 1 处，移除 1 处）"),
            "deferred-then-committed scan MUST preserve real v1->v2 diff, got: {}",
            settled_entry.body
        );
        assert!(
            settled_entry.body.contains("决策升级：改为自动对账并降低风险 40%"),
            "expected added clause on settled deferred entry, got: {}",
            settled_entry.body
        );
        assert!(
            settled_entry.body.contains("旧条款：采用人工对账"),
            "expected removed clause on settled deferred entry, got: {}",
            settled_entry.body
        );
        assert!(
            !settled_entry.body.contains("未检测到新增或删除"),
            "settled deferred entry must never wipe out diff with empty re-save message"
        );

        // Scan 3 (no edits): committed cleanly -> unchanged == 1.
        let DesktopView::WatchedFolderScanResult { results: d3 } = root
            .scan_watched_folder_with_enqueuer(Some(&defer_fid), |_| EnqueueOutcome::default())
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(d3[0].modified, 0);
        assert_eq!(d3[0].unchanged, 1);
    }
}
