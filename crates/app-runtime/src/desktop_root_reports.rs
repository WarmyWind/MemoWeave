//! Explicit owner actions and current evidence for the native report reader.
use super::*;
use memoweave_execution::{BoundOutputRoot, verification::ArtifactError};
use memoweave_reporting::*;
use memoweave_retrieval::ContextGap;
use std::collections::BTreeMap;

use crate::report_output_picker;

fn changed() -> UiError {
    error("report_changed", "汇报或可用资料已变化，请刷新后再核对。")
}

fn status(state: &ReportCheckState) -> ReportStatus {
    match state {
        ReportCheckState::VerifiedFromBasis => ReportStatus::VerifiedFromBasis,
        ReportCheckState::NeedsRecheck => ReportStatus::NeedsRecheck,
        ReportCheckState::SourceWithdrawn => ReportStatus::SourceWithdrawn,
    }
}

fn body_block(block: &ReportBlock) -> ReportBodyBlock {
    match block {
        ReportBlock::Heading { level, text } => ReportBodyBlock::Heading {
            level: *level,
            text: text.clone(),
        },
        ReportBlock::Paragraph { text, sources } => ReportBodyBlock::Paragraph {
            text: text.clone(),
            sources: sources.clone(),
        },
        ReportBlock::List { items, sources } => ReportBodyBlock::List {
            items: items.clone(),
            sources: sources.clone(),
        },
        ReportBlock::Table {
            headers,
            rows,
            sources,
        } => ReportBodyBlock::Table {
            headers: headers.clone(),
            rows: rows.clone(),
            sources: sources.clone(),
        },
    }
}

impl DesktopRoot {
    pub(super) fn report_stamp(&self) -> Result<PolicyCacheStamp, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "开启本机工作记忆后即可生成并查阅工作汇报。",
            ));
        }
        let stamp = self.profile.policy().cache_stamp().map_err(|_| changed())?;
        if stamp.epochs.deletion != self.lifecycle.deletion_epoch() {
            return Err(changed());
        }
        Ok(stamp)
    }

    fn report_write_stamp(&self, expected: u64) -> Result<PolicyCacheStamp, UiError> {
        let stamp = self.report_stamp()?;
        if stamp.epochs.policy != expected
            || !self.profile.memory_allowed(Stage::Persist)
            || self.controls.blocked()
        {
            return Err(changed());
        }
        Ok(stamp)
    }

    pub(super) fn work_reports(&self, after: Option<EntityId>) -> Result<DesktopView, UiError> {
        let stamp = self.report_stamp()?;
        let page = self
            .modules
            .reports
            .long_term_page(&stamp.epochs, after, 12)
            .map_err(|_| changed())?;
        let meta = self.kb.list_reports_meta().unwrap_or_default();
        let reports = page
            .reports
            .into_iter()
            .filter(|row| !meta.get(&row.id.to_string()).is_some_and(|m| m.deleted))
            .map(|row| {
                let archived = meta
                    .get(&row.id.to_string())
                    .is_some_and(|m| m.archived);
                ReportRow {
                    id: row.id,
                    title: row.title,
                    period: row.period,
                    project: row.project.map(|id| self.report_project_name(id)),
                    revision: row.body_revision,
                    status: status(&row.check_state),
                    archived,
                }
            })
            .collect();
        if !self.profile.policy().cache_is_current(&stamp)
            || self.lifecycle.deletion_epoch() != stamp.epochs.deletion
        {
            return Err(changed());
        }
        Ok(DesktopView::WorkReports {
            reports,
            next: page.next,
            policy_revision: stamp.epochs.policy,
        })
    }

    fn report_project_name(&self, id: EntityId) -> String {
        self.modules
            .memory
            .resolve_entity(id)
            .map(|entry| entry.entity.name)
            .unwrap_or_else(|_| "项目待核对".into())
    }

    pub(super) fn delete_work_report(&self, id: EntityId) -> Result<DesktopView, UiError> {
        let _stamp = self.report_stamp()?;
        let updated = self.kb.set_report_meta(id, None, Some(true))?;
        Ok(DesktopView::WorkReportMutated {
            report: id,
            deleted: updated.deleted,
            archived: updated.archived,
        })
    }

    pub(super) fn archive_work_report(
        &self,
        id: EntityId,
        archived: bool,
    ) -> Result<DesktopView, UiError> {
        let _stamp = self.report_stamp()?;
        let updated = self.kb.set_report_meta(id, Some(archived), None)?;
        Ok(DesktopView::WorkReportMutated {
            report: id,
            deleted: updated.deleted,
            archived: updated.archived,
        })
    }

    pub(super) fn work_report(&self, id: EntityId) -> Result<DesktopView, UiError> {
        let stamp = self.report_stamp()?;
        let report = self
            .modules
            .reports
            .load(id, &UseScope::LongTerm, &stamp.epochs)
            .map_err(|_| changed())?;
        self.report_view(&report, &stamp)
    }

    fn report_view(
        &self,
        report: &ReportEditor,
        stamp: &PolicyCacheStamp,
    ) -> Result<DesktopView, UiError> {
        let body = report.current();
        let basis = report.body_basis();
        let mut by_id = BTreeMap::new();
        for fact in &basis.facts {
            for source in &fact.sources {
                by_id
                    .entry(source.id.as_str())
                    .or_insert((source, Some(fact.event_id)));
            }
        }
        for source in &basis.remaining_sources {
            by_id.entry(source.id.as_str()).or_insert((source, None));
        }
        let mut sources = Vec::new();
        for (index, label) in body.ast.source_index.iter().enumerate() {
            let &(source, event) = by_id.get(label.id.as_str()).ok_or_else(changed)?;
            let resolved = self
                .modules
                .sources
                .resolve(&source.reference, &UseScope::LongTerm)
                .map_err(|_| changed())?;
            sources.push(ReportEvidenceView {
                id: source.id.clone(),
                label: format!("来源 {}", index + 1),
                quote: resolved.exact_text,
                event,
            });
        }
        let project = basis.coverage.as_ref().and_then(|coverage| coverage.project)
            .map(|id| self.report_project_name(id));
        if !self.profile.policy().cache_is_current(stamp)
            || self.lifecycle.deletion_epoch() != stamp.epochs.deletion
        {
            return Err(changed());
        }
        let last_output = |format| {
            report
                .disk_versions()
                .iter()
                .filter(|entry| entry.format == format)
                .map(|entry| entry.body_revision.number)
                .max()
        };
        Ok(DesktopView::WorkReport {
            report: Box::new(ReportReaderView {
                body: body.revision.clone(),
                title: body.ast.title.clone(),
                status: status(&body.check_state),
                edited: body.edited_by_user,
                newer_basis: report
                    .has_new_facts()
                    .then(|| report.available_basis().revision.clone()),
                coverage: basis.coverage.as_ref().map(|coverage| ReportCoverageView {
                    period: coverage.period.clone(),
                    project,
                    timezone: coverage.timezone.clone(),
                    knowledge_as_of: coverage.knowledge_as_of.clone(),
                    business_as_of: coverage.business_as_of.clone(),
                    // Match report body count strictly: total verified records = known + unknown_occurrence
                    candidate_count: coverage
                        .candidate_count
                        .saturating_add(coverage.unknown_occurrence_count),
                    unknown_occurrence_count: coverage.unknown_occurrence_count,
                }),
                blocks: body.ast.blocks.iter().map(body_block).collect(),
                sources,
                markdown_revision: last_output(ReportOutputFormat::Markdown),
                docx_revision: last_output(ReportOutputFormat::Docx),
                policy_revision: stamp.epochs.policy,
            }),
        })
    }

    fn sheet_request(
        &self,
        id: EntityId,
        operation: RunId,
        period: TimeRange,
        at: TimeMark,
        epochs: Epochs,
        project: Option<EntityId>,
    ) -> Result<SheetRequest, UiError> {
        let business_as_of = if period.end.utc > at.utc {
            period.end.clone()
        } else {
            at.clone()
        };
        Ok(SheetRequest {
            spec: ReportSpec {
                schema_version: 1,
                report_id: RunId::try_from(id.as_uuid()).map_err(|_| changed())?,
                question_id: operation,
                project,
                period,
                timezone: at.original_timezone.clone(),
                business_as_of,
                knowledge_as_of: at,
                audience: None,
                instruction: "核对报告期内已有工作的阶段、贡献与来源，并独立显示期外相关进展。"
                    .into(),
            },
            use_scope: UseScope::LongTerm,
            epochs,
            capture_gaps: vec![ContextGap {
                code: "period_capture_unverified".into(),
                description: "只有已保存并形成工作事件的资料可用于此稿，采集覆盖未核实。".into(),
                relevant_sources: vec![],
                competing_objects: vec![],
            }],
        })
    }

    pub(super) fn create_work_report(
        &self,
        operation: RunId,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        let at = now();
        let period = ReportSpec::previous_month(&at).map_err(|_| changed())?;
        self.create_report_in_scope(operation, expected_policy, period, at, None)
    }

    pub(super) fn create_scoped_work_report(
        &self,
        operation: RunId,
        expected_policy: u64,
        start: &str,
        end: &str,
        project: Option<EntityId>,
    ) -> Result<DesktopView, UiError> {
        let invalid_dates = || error("invalid_report_period", "请核对汇报的起止日期。");
        let at = now();
        let start = chrono::NaiveDate::parse_from_str(start, "%Y-%m-%d").map_err(|_| invalid_dates())?;
        let end = chrono::NaiveDate::parse_from_str(end, "%Y-%m-%d").map_err(|_| invalid_dates())?;
        let period = ReportSpec::for_dates(&at, start, end).map_err(|_| invalid_dates())?;
        self.create_report_in_scope(operation, expected_policy, period, at, project)
    }

    fn create_report_in_scope(
        &self,
        operation: RunId,
        expected_policy: u64,
        period: TimeRange,
        at: TimeMark,
        project: Option<EntityId>,
    ) -> Result<DesktopView, UiError> {
        let _serial = self.report_edits.try_lock().map_err(|_| changed())?;
        let stamp = self.report_write_stamp(expected_policy)?;
        if let Some(project) = project {
            let valid_project = self.modules.memory.resolve_entity(project).is_ok_and(|entry|
                entry.entity.kind == memoweave_memory::EntityKind::Project && entry.entity.id == project);
            if !valid_project {
                return Err(error("report_project_unavailable", "这个项目当前不可用，请重新选择。"));
            }
        }
        let id = EntityId::try_from(operation.as_uuid()).map_err(|_| changed())?;
        if let Ok(existing) = self
            .modules
            .reports
            .load(id, &UseScope::LongTerm, &stamp.epochs)
        {
            if !existing.body_basis().coverage.as_ref().is_some_and(|coverage| {
                coverage.project == project && coverage.period == period
            }) {
                return Err(changed());
            }
            return self.report_view(&existing, &stamp);
        }
        self.ensure_reported_events_for_period(&period, &stamp.epochs);
        // Capture knowledge_as_of AFTER adopting in-period live observations so newly adopted
        // events (whose recorded_at is stamped during adoption) are immediately visible to PeriodScanner.
        let fresh_at = {
            let candidate = now();
            if candidate.utc >= at.utc { candidate } else { at }
        };
        let request = self.sheet_request(id, operation, period, fresh_at.clone(), stamp.epochs.clone(), project)?;
        let context = ReportWriteContext {
            operation: JobId::try_from(operation.as_uuid()).map_err(|_| changed())?,
            id,
            use_scope: UseScope::LongTerm,
            epochs: stamp.epochs.clone(),
            expected_generation: 0,
        };
        let report = self.with_report_work(&stamp, || {
            let sheet = self.report_engine.enumerate(request)?;
            let plan = ReportPlan::chronological(&sheet);
            self.modules
                .reports
                .create(&context, &self.report_engine, &sheet, &plan, fresh_at)
        })?;
        self.report_view(&report, &stamp)
    }

    pub(super) fn refresh_work_report(
        &self,
        operation: RunId,
        id: EntityId,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        let _serial = self.report_edits.try_lock().map_err(|_| changed())?;
        let stamp = self.report_write_stamp(expected_policy)?;
        let report = self
            .modules
            .reports
            .load(id, &UseScope::LongTerm, &stamp.epochs)
            .map_err(|_| changed())?;
        let coverage = report
            .available_basis()
            .coverage
            .as_ref()
            .ok_or_else(changed)?;
        self.ensure_reported_events_for_period(&coverage.period, &stamp.epochs);
        let at = now();
        let request = self.sheet_request(
            id,
            operation,
            coverage.period.clone(),
            at.clone(),
            stamp.epochs.clone(),
            coverage.project,
        )?;
        let context = ReportWriteContext {
            operation: JobId::try_from(operation.as_uuid()).map_err(|_| changed())?,
            id,
            use_scope: UseScope::LongTerm,
            epochs: stamp.epochs.clone(),
            expected_generation: report.storage_generation(),
        };
        let report = self.with_report_work(&stamp, || {
            let sheet = self.report_engine.enumerate(request)?;
            let plan = ReportPlan::chronological(&sheet);
            self.modules
                .reports
                .offer_basis(&context, &self.report_engine, &sheet, &plan, at)
        })?;
        self.report_view(&report, &stamp)
    }

    pub(super) fn apply_work_report_basis(
        &self,
        operation: RunId,
        body: &RevisionRef,
        basis: &RevisionRef,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        let _serial = self.report_edits.try_lock().map_err(|_| changed())?;
        let stamp = self.report_write_stamp(expected_policy)?;
        let report = self
            .modules
            .reports
            .load(body.entity_id, &UseScope::LongTerm, &stamp.epochs)
            .map_err(|_| changed())?;
        if &report.current().revision != body
            || &report.available_basis().revision != basis
            || !report.has_new_facts()
        {
            return Err(changed());
        }
        let confirmation = report.regenerate_confirmation();
        let (witness, epochs) =
            self.user_inputs
                .publish("采用报告底稿", expected_policy, |_| confirmation)?;
        let active = self.report_write_stamp(epochs.policy)?;
        if active.epochs != epochs {
            return Err(changed());
        }
        let context = ReportWriteContext {
            operation: JobId::try_from(operation.as_uuid()).map_err(|_| changed())?,
            id: body.entity_id,
            use_scope: UseScope::LongTerm,
            epochs,
            expected_generation: report.storage_generation(),
        };
        let report = self.with_report_work(&active, || {
            self.modules.reports.regenerate(&context, witness, now())
        })?;
        self.report_view(&report, &active)
    }

    pub(super) fn edit_report_text(
        &self,
        operation: RunId,
        body: &RevisionRef,
        block: u32,
        text: &str,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        let _serial = self.report_edits.try_lock().map_err(|_| changed())?;
        let stamp = self.report_write_stamp(expected_policy)?;
        let id = body.entity_id;
        let report = self
            .modules
            .reports
            .load(id, &UseScope::LongTerm, &stamp.epochs)
            .map_err(|_| changed())?;
        if &report.current().revision != body
            || report.current().check_state == ReportCheckState::SourceWithdrawn
        {
            return Err(changed());
        }
        let mut ast = report.current().ast.clone();
        let Some(ReportBlock::Paragraph {
            text: previous,
            sources,
        }) = ast.blocks.get_mut(block as usize)
        else {
            return Err(changed());
        };
        if sources.is_empty() {
            return Err(changed());
        }
        if text == previous {
            return self.report_view(&report, &stamp);
        }
        if text.trim().is_empty() {
            return Err(error("report_text_invalid", "请填写要保存的汇报正文。"));
        }
        *previous = text.to_owned();
        ast.validate().map_err(|_| {
            error(
                "report_text_invalid",
                "请输入汇报正文，长度需符合编辑范围。",
            )
        })?;
        let confirmation = report
            .edit_confirmation(body, &ast)
            .map_err(|_| changed())?;
        let (witness, epochs) =
            self.user_inputs
                .publish("报告正文编辑", expected_policy, |_| confirmation)?;
        let active = self.report_write_stamp(epochs.policy)?;
        if active.epochs != epochs {
            return Err(changed());
        }
        let context = ReportWriteContext {
            operation: JobId::try_from(operation.as_uuid()).map_err(|_| changed())?,
            id,
            use_scope: UseScope::LongTerm,
            epochs,
            expected_generation: report.storage_generation(),
        };
        let report = self.with_report_work(&active, || {
            self.modules.reports.edit(&context, ast, witness, now())
        })?;
        self.report_view(&report, &active)
    }

    pub(super) fn export_work_report(
        &self,
        body: &RevisionRef,
        format: ReportExportFormat,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        let format = match format {
            ReportExportFormat::Markdown => ReportOutputFormat::Markdown,
            ReportExportFormat::Docx => ReportOutputFormat::Docx,
        };
        let stamp = self.report_write_stamp(expected_policy)?;
        let report = self
            .modules
            .reports
            .load(body.entity_id, &UseScope::LongTerm, &stamp.epochs)
            .map_err(|_| changed())?;
        if &report.current().revision != body
            || report.current().check_state == ReportCheckState::SourceWithdrawn
        {
            return Err(changed());
        }
        if !report.has_unexported_changes(format) {
            return self.report_view(&report, &stamp);
        }
        let Some(directory) = report_output_picker::choose()? else {
            return self.work_report(body.entity_id);
        };
        self.save_work_report_to(body, format, expected_policy, &directory)
    }

    fn save_work_report_to(
        &self,
        body: &RevisionRef,
        format: ReportOutputFormat,
        expected_policy: u64,
        directory: &Path,
    ) -> Result<DesktopView, UiError> {
        let _serial = self.report_edits.try_lock().map_err(|_| changed())?;
        let stamp = self.report_write_stamp(expected_policy)?;
        let report = self
            .modules
            .reports
            .load(body.entity_id, &UseScope::LongTerm, &stamp.epochs)
            .map_err(|_| changed())?;
        let version = report.current();
        if &version.revision != body || version.check_state == ReportCheckState::SourceWithdrawn {
            return Err(changed());
        }
        if !report.has_unexported_changes(format) {
            return self.report_view(&report, &stamp);
        }
        let root = BoundOutputRoot::register(
            Resource {
                channel: Channel::OutputDirectory,
                id: format!("report:{}", body.revision_id),
            },
            directory,
        )
        .map_err(output_error)?;
        let profile = self.profile.clone();
        let stable = stamp.clone();
        let saved = self
            .works
            .execute(
                UseScope::LongTerm,
                Arc::new(move || {
                    profile.memory_allowed(Stage::Persist)
                        && profile.policy().cache_is_current(&stable)
                }),
                |permit| {
                    let live = || {
                        permit.is_live()
                            && self.lifecycle.deletion_epoch() == stamp.epochs.deletion
                            && version.dependencies.iter().all(|source| {
                                self.modules
                                    .sources
                                    .resolve(source, &UseScope::LongTerm)
                                    .is_ok()
                            })
                    };
                    let proof = self
                        .modules
                        .artifacts
                        .save_report_revision(version, format, &stamp.epochs, &root, &live)
                        .map_err(output_error)?;
                    let bytes = self
                        .modules
                        .artifacts
                        .read_verified(&proof, &root, &live)
                        .map_err(output_error)?;
                    let receipt = proof.receipt();
                    let readback = ReportOutputReadback::from_root_readback(
                        version,
                        format,
                        receipt.artifact,
                        &bytes,
                        receipt.verified_at.clone(),
                    )
                    .map_err(|_| changed())?;
                    let context = ReportWriteContext {
                        operation: JobId::try_from(receipt.artifact.as_uuid())
                            .map_err(|_| changed())?,
                        id: body.entity_id,
                        use_scope: UseScope::LongTerm,
                        epochs: stamp.epochs.clone(),
                        expected_generation: report.storage_generation(),
                    };
                    let saved = self
                        .modules
                        .reports
                        .record_output(&context, readback)
                        .map_err(|_| output_error(ArtifactError::Unknown))?;
                    Ok::<_, UiError>((saved, receipt.leaf_name.clone()))
                },
            )
            .map_err(|_| changed())??;
        let (saved, filename) = saved;
        let DesktopView::WorkReport { report } = self.report_view(&saved, &stamp)? else {
            return Err(changed());
        };
        Ok(DesktopView::WorkReportExported { report, filename })
    }

    fn ensure_reported_events_for_period(&self, period: &TimeRange, epochs: &Epochs) {
        use memoweave_understanding::{
            Contribution, EvidenceLevel, FieldEvidence, ObservationOrigin, WorkEventProposal,
            WorkStage, episodes::ObservationInput, outcomes::OutcomeCommand,
        };
        use sha2::{Digest, Sha256};

        if !self.profile.memory_allowed(Stage::Persist) {
            return;
        }
        let live: crate::work_registry::WorkGate = Arc::new({
            let profile = self.profile.clone();
            move || profile.memory_allowed(Stage::Persist)
        });

        let deterministic_ids = |seed: &str| -> Option<(RunId, JobId)> {
            let digest = Sha256::digest(seed.as_bytes());
            let mut bytes: [u8; 16] = digest[..16].try_into().ok()?;
            bytes[6] = (bytes[6] & 15) | 0x50;
            bytes[8] = (bytes[8] & 63) | 0x80;
            let uuid = uuid::Uuid::from_bytes(bytes);
            Some((RunId::try_from(uuid).ok()?, JobId::try_from(uuid).ok()?))
        };

        let known_projects: Vec<(EntityId, String)> = self
            .modules
            .memory
            .find_entities("", None)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| {
                e.entity.kind == memoweave_memory::EntityKind::Project
                    && e.entity.redirected_to.is_none()
            })
            .map(|e| (e.entity.id, e.entity.name))
            .collect();

        let zone: chrono_tz::Tz = period
            .start
            .original_timezone
            .parse()
            .unwrap_or(chrono_tz::Asia::Shanghai);
        let period_start_date = period.start.utc.with_timezone(&zone).date_naive();
        let period_end_date = (period.end.utc - chrono::Duration::milliseconds(1))
            .with_timezone(&zone)
            .date_naive();
        let in_period = |record: &SourceRecord| -> bool {
            match &record.time.occurred {
                OccurrenceTime::Known { at } => {
                    return at.utc >= period.start.utc && at.utc < period.end.utc;
                }
                OccurrenceTime::Interval { range } => {
                    return range.start.utc < period.end.utc && range.end.utc >= period.start.utc;
                }
                OccurrenceTime::Unknown { .. } => {
                    let mtime_raw = self
                        .modules
                        .sources
                        .imported_modified_at(&record.source)
                        .map(|m| m.utc.timestamp_millis())
                        .filter(|&ms| ms >= crate::folder_organizer::MIN_VALID_WORK_MS);
                    let ref_now_ms = period.end.utc.timestamp_millis();
                    let explicit_hint = crate::folder_organizer::extract_explicit_period_ms(
                        &record.display_name,
                        ref_now_ms,
                    );
                    let resolved_ms = match (mtime_raw, explicit_hint) {
                        (Some(m), Some(h)) if m.saturating_sub(h) > 30 * 86_400_000 => Some(h),
                        (Some(m), _) => Some(m),
                        (None, Some(h)) => Some(h),
                        (None, None) => None,
                    };
                    if let Some(work_ms) = resolved_ms
                        && let Some(dt) = chrono::DateTime::from_timestamp_millis(work_ms)
                    {
                        let m_date = dt.with_timezone(&zone).date_naive();
                        return m_date >= period_start_date && m_date <= period_end_date;
                    }
                }
            }
            let cap = record.time.captured_at.utc;
            let rec = record.time.recorded_at.utc;
            (cap >= period.start.utc && cap < period.end.utc)
                || (rec >= period.start.utc && rec < period.end.utc)
        };

        // 1. Ensure captured live observations (mic / window OCR / phone audio) in period have Reported events.
        let mut cursor = None;
        for _ in 0..4 {
            let Ok(page) = self.modules.episodes.long_term_page(cursor, 48) else {
                break;
            };
            let next_cursor = page.next;
            for ep in page.items {
                let Some(obs) = ep.record.episode.observations.first() else {
                    continue;
                };
                let Ok(record) = self
                    .modules
                    .sources
                    .current(&obs.source, &UseScope::LongTerm)
                else {
                    continue;
                };
                if !in_period(&record) {
                    continue;
                }
                let Ok(resolved) = self
                    .modules
                    .sources
                    .resolve(obs, &UseScope::LongTerm)
                else {
                    continue;
                };
                let raw_text = resolved.exact_text.unwrap_or_default();
                let trimmed = raw_text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let (aligned_ref, aligned_quote) = (obs.clone(), Some(raw_text.clone()));
                let origin = match record.kind {
                    SourceKind::Screen => ObservationOrigin::VisibleState,
                    SourceKind::Microphone | SourceKind::SystemAudio => {
                        ObservationOrigin::Utterance
                    }
                    // ImportedDocument, ImportedImage & ImportedAudio are adopted idempotently by Step 2.
                    _ => continue,
                };
                let Some((action, operation)) = deterministic_ids(&format!(
                    "memoweave:reported-episode-v1:{}",
                    ep.record.episode.id
                )) else {
                    continue;
                };
                let matched_project = known_projects
                    .iter()
                    .find(|(_, name)| raw_text.contains(name.as_str()));
                let kind_label = match record.kind {
                    SourceKind::Screen => "窗口观察记录",
                    SourceKind::Microphone | SourceKind::SystemAudio => "语音转写记录",
                    _ => "工作资料记录",
                };
                let extent = if let Some((_, pname)) = matched_project {
                    format!("{kind_label}（{pname}）：{}", record.display_name.trim())
                } else {
                    format!("{kind_label}：{}", record.display_name.trim())
                };
                self.proof.register_reported(action, None, extent);
                let _ = self.modules.outcomes.adopt(OutcomeCommand {
                    operation,
                    logical_action: action,
                    proposal: WorkEventProposal {
                        schema_version: 1,
                        proposal_id: action,
                        episode_id: ep.record.episode.id,
                        thread_id: None,
                        project: matched_project.map(|(id, _)| *id),
                        actor: None,
                        stage: WorkStage::Mentioned,
                        level: EvidenceLevel::Reported,
                        origin,
                        model_generated: true,
                        contribution: Contribution::Unknown,
                        evidence: vec![FieldEvidence {
                            field: "summary".into(),
                            reference: aligned_ref,
                            exact_quote: aligned_quote,
                        }],
                        claimed_receipt: None,
                        use_scope: UseScope::LongTerm,
                    },
                    object: None,
                    links: vec![],
                    epochs: epochs.clone(),
                });
            }
            if next_cursor.is_none() {
                break;
            }
            cursor = next_cursor;
        }

        // 2. Ensure imported documents/audio in period have Reported events linked to any detected Project entity.
        if let Ok(overviews) = self.imports.batches() {
            for overview in overviews.into_iter().take(24) {
                let Ok(batch) = self.imports.batch(overview.id) else {
                    continue;
                };
                if batch.cancelled {
                    continue;
                }
                for item in batch.items.into_iter().take(32) {
                    let Ok(record) = self
                        .modules
                        .sources
                        .current(&item.source, &UseScope::LongTerm)
                    else {
                        continue;
                    };
                    if !in_period(&record) {
                        continue;
                    }
                    let Ok(view) = self
                        .modules
                        .sources
                        .view(&item.source, &UseScope::LongTerm)
                    else {
                        continue;
                    };
                    let Some(first_unit) = view.units.iter().find(|u| !u.text.trim().is_empty())
                    else {
                        continue;
                    };
                    let trimmed_start = first_unit.text.len() - first_unit.text.trim_start().len();
                    let start_char = first_unit.text[..trimmed_start].chars().count() as u32;
                    let snippet: String = first_unit.text.trim().chars().take(160).collect();
                    let end_char = start_char.saturating_add(snippet.chars().count() as u32);
                    let evidence = EvidenceRef {
                        source: record.source.clone(),
                        source_revision: record.revision.clone(),
                        locator: EvidenceLocator::Text {
                            unit: first_unit.unit.clone(),
                            start_char,
                            end_char,
                        },
                    };
                    let exact_quote = self
                        .modules
                        .sources
                        .resolve(&evidence, &UseScope::LongTerm)
                        .ok()
                        .and_then(|r| r.exact_text)
                        .filter(|t| !t.trim().is_empty());
                    let origin = match record.kind {
                        SourceKind::ImportedDocument | SourceKind::ImportedImage => {
                            ObservationOrigin::ImportedMaterial
                        }
                        SourceKind::ImportedAudio => ObservationOrigin::Utterance,
                        _ => continue,
                    };
                    let Some((action, operation)) = deterministic_ids(&format!(
                        "memoweave:reported-source-v1:{}",
                        record.source.idempotency_key()
                    )) else {
                        continue;
                    };
                    let matched_project = known_projects
                        .iter()
                        .find(|(_, name)| first_unit.text.contains(name.as_str()));
                    let Ok(episode_id) = self.observation_admission.ingest_observation(
                        &self.modules.episodes,
                        ObservationInput {
                            operation_id: operation,
                            producer_item: format!(
                                "reported-source:{}",
                                record.source.idempotency_key()
                            ),
                            evidence: evidence.clone(),
                            origin: origin.clone(),
                            lane: "imported-memory".into(),
                            topic: None,
                            possible_thread_ids: vec![],
                            use_scope: UseScope::LongTerm,
                            processing_epochs: epochs.clone(),
                        },
                        live.clone(),
                    ) else {
                        continue;
                    };
                    let extent = if let Some((_, pname)) = matched_project {
                        format!("资料记录（{pname}）：{}", record.display_name.trim())
                    } else {
                        format!("资料记录：{}", record.display_name.trim())
                    };
                    self.proof.register_reported(action, None, extent);
                    let _ = self.modules.outcomes.adopt(OutcomeCommand {
                        operation,
                        logical_action: action,
                        proposal: WorkEventProposal {
                            schema_version: 1,
                            proposal_id: action,
                            episode_id,
                            thread_id: None,
                            project: matched_project.map(|(id, _)| *id),
                            actor: None,
                            stage: WorkStage::Mentioned,
                            level: EvidenceLevel::Reported,
                            origin,
                            model_generated: true,
                            contribution: Contribution::Unknown,
                            evidence: vec![FieldEvidence {
                                field: "summary".into(),
                                reference: evidence,
                                exact_quote,
                            }],
                            claimed_receipt: None,
                            use_scope: UseScope::LongTerm,
                        },
                        object: None,
                        links: vec![],
                        epochs: epochs.clone(),
                    });
                }
            }
        }
    }

    fn with_report_work<T>(
        &self,
        stamp: &PolicyCacheStamp,
        work: impl FnOnce() -> Result<T, ReportingError>,
    ) -> Result<T, UiError> {
        let profile = self.profile.clone();
        let stamp = stamp.clone();
        self.works
            .execute(
                UseScope::LongTerm,
                Arc::new(move || {
                    profile.memory_allowed(Stage::Persist)
                        && profile.policy().cache_is_current(&stamp)
                }),
                |_| work(),
            )
            .map_err(|_| changed())?
            .map_err(|_| changed())
    }
}

fn output_error(error_kind: ArtifactError) -> UiError {
    match error_kind {
        ArtifactError::Collision => error(
            "report_output_collision",
            "此文件名已被占用，请选择另一个本机文件夹。",
        ),
        ArtifactError::Unknown | ArtifactError::Persistence => error(
            "report_output_unknown",
            "文件结果待核对，请重新选择原文件夹核验这份导出。",
        ),
        ArtifactError::Stale => changed(),
        _ => error(
            "report_output_unavailable",
            "本机导出暂不可用，请核对目标文件夹和汇报状态。",
        ),
    }
}
