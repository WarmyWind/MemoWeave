//! Rebuild authenticated reports and retain their original output receipts.
use crate::{
    editing::{StoredReport, basis_evidence},
    report_store::report_input_hash,
    *,
};
use memoweave_domain::{
    ports::{LifecycleCommand, PortableKind, PortableObject},
    *,
};
use memoweave_ingestion::EvidenceRef;
use memoweave_policy::UseScope;
use memoweave_storage::{CommandSpec, InitialRevision, Migration, StorageError, TxContext};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub fn report_recovery_migration() -> Migration {
    Migration {
        owner: "RPT",
        version: 4,
        tables: &["rpt_recovered_versions", "rpt_recovered_offers"],
        sql: "CREATE TABLE rpt_recovered_versions(
            revision_id TEXT PRIMARY KEY, report_id TEXT NOT NULL,
            history_json TEXT, outputs_json TEXT NOT NULL
        ); CREATE TABLE rpt_recovered_offers(report_id TEXT PRIMARY KEY,basis_json TEXT NOT NULL);",
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportRecoveryControl {
    reports: BTreeMap<EntityId, ReportHead>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportHead {
    current: RevisionRef,
    available: RevisionRef,
    available_sha256: Option<String>,
    generation: u64,
    versions: BTreeMap<RevisionId, ReportProof>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportProof {
    body_sha256: String,
    basis_sha256: String,
    outputs: BTreeMap<EntityId, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveredReportRevision {
    pub body: ReportBodyVersion,
    pub basis: ReportBasisVersion,
    /// Receipts for the original exported bytes. Local file availability is
    /// checked by the destination's artifact service independently.
    #[serde(rename = "disk_versions")]
    pub original_outputs: Vec<ReportDiskVersion>,
}

#[derive(Debug, Clone)]
pub struct RecoveredReport {
    pub current: RecoveredReportRevision,
    pub expected_available_basis: RevisionRef,
    pub available_basis: Option<ReportBasisVersion>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OfferedBasis {
    report: EntityId,
    available_basis: ReportBasisVersion,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Transfer {
    Version(Box<RecoveredReportRevision>),
    Offer(Box<OfferedBasis>),
}

#[derive(Default, Serialize)]
pub struct PreparedReports {
    active: BTreeMap<EntityId, StoredReport>,
    versions: BTreeMap<RevisionId, RecoveredReportRevision>,
    detached_offers: BTreeMap<EntityId, ReportBasisVersion>,
}

#[derive(Debug, Clone, Copy)]
pub struct ReportRecoveryReceipt {
    pub reports: usize,
    pub body_versions: usize,
    pub basis_versions: usize,
    pub original_outputs: usize,
    pub sequence: u64,
}

fn version_evidence<'a>(
    body: &'a ReportBodyVersion,
    basis: &'a ReportBasisVersion,
) -> Vec<&'a EvidenceRef> {
    body.dependencies
        .iter()
        .chain(basis_evidence(basis))
        .collect()
}

fn basis_for<'a>(
    report: &'a StoredReport,
    body: &ReportBodyVersion,
) -> Option<&'a ReportBasisVersion> {
    report
        .bases
        .get(&body.basis.number)
        .filter(|basis| basis.revision == body.basis)
}

impl ReportRecoveryControl {
    pub fn is_empty(&self) -> bool {
        self.reports.is_empty()
    }

    pub(crate) fn includes_report(&self, id: EntityId) -> bool {
        self.reports.contains_key(&id)
    }

    pub fn collect(
        repository: &ReportRepository,
        command: &LifecycleCommand,
        eligible: impl Fn(EntityId) -> bool,
    ) -> Result<Self, ReportingError> {
        let targets = command
            .targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        let granted = |evidence: &[&EvidenceRef]| {
            !evidence.is_empty()
                && evidence
                    .iter()
                    .all(|e| targets.contains(&e.source.idempotency_key()))
                && repository
                    .validate_evidence(&UseScope::LongTerm, evidence)
                    .is_ok()
        };
        let mut control = Self::default();
        for (id, scope) in repository.identities()? {
            if scope != UseScope::LongTerm
                || !eligible(id)
                || repository
                    .allowed(id, &scope, &command.scope.epochs)
                    .is_err()
            {
                continue;
            }
            let report = repository.raw(id, &scope)?;
            let offer = report.available_basis();
            let available_sha256 = granted(&basis_evidence(offer).collect::<Vec<_>>())
                .then(|| report_input_hash(offer))
                .transpose()?;
            let mut versions = BTreeMap::new();
            for body in report.stored.bodies.values() {
                let basis = basis_for(&report.stored, body).ok_or(ReportingError::Incomplete)?;
                if !granted(&version_evidence(body, basis)) {
                    continue;
                }
                let mut outputs = BTreeMap::new();
                for disk in report
                    .disk_versions()
                    .iter()
                    .filter(|disk| disk.body_revision == body.revision)
                {
                    outputs.insert(disk.artifact, report_input_hash(disk)?);
                }
                versions.insert(
                    body.revision.revision_id,
                    ReportProof {
                        body_sha256: report_input_hash(body)?,
                        basis_sha256: report_input_hash(basis)?,
                        outputs,
                    },
                );
            }
            if !versions.is_empty() || available_sha256.is_some() {
                control.reports.insert(
                    id,
                    ReportHead {
                        current: report.current().revision.clone(),
                        available: offer.revision.clone(),
                        available_sha256,
                        generation: report.storage_generation(),
                        versions,
                    },
                );
            }
        }
        Ok(control)
    }
}

impl ReportProof {
    fn matches(&self, body: &ReportBodyVersion, basis: &ReportBasisVersion) -> bool {
        body.basis == basis.revision
            && report_input_hash(body).is_ok_and(|hash| hash == self.body_sha256)
            && report_input_hash(basis).is_ok_and(|hash| hash == self.basis_sha256)
    }

    fn includes_output(&self, output: &ReportDiskVersion) -> bool {
        self.outputs
            .get(&output.artifact)
            .is_some_and(|hash| report_input_hash(output).is_ok_and(|actual| &actual == hash))
    }
}

impl ReportHead {
    fn includes_offer(&self, basis: &ReportBasisVersion) -> bool {
        self.available == basis.revision
            && self
                .available_sha256
                .as_ref()
                .is_some_and(|hash| report_input_hash(basis).is_ok_and(|actual| &actual == hash))
    }
}

impl ReportRepository {
    pub fn with_recovery_control(mut self, control: Arc<ReportRecoveryControl>) -> Self {
        self.recovery = Some(control);
        self.published_recovery = false;
        self
    }

    pub fn with_published_recovery(mut self, control: Arc<ReportRecoveryControl>) -> Self {
        self.recovery = Some(control);
        self.published_recovery = true;
        self
    }

    pub fn prepare_recovery(
        &self,
        archive: impl IntoIterator<Item = PortableObject>,
        epochs: &Epochs,
    ) -> Result<PreparedReports, ReportingError> {
        let control = self.recovery.as_ref().ok_or(ReportingError::Incomplete)?;
        let mut plan = PreparedReports::default();
        let mut offers = BTreeMap::new();
        let mut revisions = BTreeMap::<EntityId, Vec<RevisionId>>::new();
        for object in archive {
            if object.module_id != "RPT" || object.kind != PortableKind::Report {
                return Err(ReportingError::Invalid);
            }
            match serde_json::from_value::<Transfer>(object.body)
                .map_err(|_| ReportingError::Invalid)?
            {
                Transfer::Version(mut version) => {
                    let id = object.revision.entity_id;
                    let Some(proof) = control
                        .reports
                        .get(&id)
                        .and_then(|head| head.versions.get(&object.revision.revision_id))
                    else {
                        continue;
                    };
                    if version.body.revision != object.revision
                        || version.body.use_scope != UseScope::LongTerm
                        || !proof.matches(&version.body, &version.basis)
                    {
                        return Err(ReportingError::Invalid);
                    }
                    if self.allowed(id, &UseScope::LongTerm, epochs).is_err()
                        || self
                            .validate_evidence(
                                &UseScope::LongTerm,
                                &version_evidence(&version.body, &version.basis),
                            )
                            .is_err()
                    {
                        continue;
                    }
                    version.original_outputs.retain(|disk| {
                        disk.body_revision == object.revision && proof.includes_output(disk)
                    });
                    if plan
                        .versions
                        .insert(object.revision.revision_id, *version)
                        .is_some()
                    {
                        return Err(ReportingError::Invalid);
                    }
                    revisions
                        .entry(id)
                        .or_default()
                        .push(object.revision.revision_id);
                }
                Transfer::Offer(offer) => {
                    let id = offer.report;
                    let basis = offer.available_basis;
                    let Some(head) = control.reports.get(&id) else {
                        continue;
                    };
                    if !head.includes_offer(&basis) {
                        continue;
                    }
                    if basis.revision != object.revision {
                        return Err(ReportingError::Invalid);
                    }
                    if self.allowed(id, &UseScope::LongTerm, epochs).is_ok()
                        && self
                            .validate_evidence(
                                &UseScope::LongTerm,
                                &basis_evidence(&basis).collect::<Vec<_>>(),
                            )
                            .is_ok()
                        && offers.insert(id, basis).is_some()
                    {
                        return Err(ReportingError::Invalid);
                    }
                }
            }
        }
        for (id, versions) in revisions {
            let head = &control.reports[&id];
            let Some(current) = plan.versions.get(&head.current.revision_id) else {
                if let Some(basis) = versions
                    .iter()
                    .map(|id| &plan.versions[id].basis)
                    .find(|basis| head.includes_offer(basis))
                {
                    offers.entry(id).or_insert_with(|| basis.clone());
                }
                continue;
            };
            if current.body.revision != head.current {
                return Err(ReportingError::Invalid);
            }
            let mut bases = BTreeMap::new();
            let mut bodies = BTreeMap::new();
            for version_id in versions {
                let version = &plan.versions[&version_id];
                if bases.get(&version.basis.revision.number).is_some_and(
                    |basis: &ReportBasisVersion| basis.revision != version.basis.revision,
                ) || bodies
                    .insert(version.body.revision.number, version.body.clone())
                    .is_some()
                {
                    return Err(ReportingError::Invalid);
                }
                bases.insert(version.basis.revision.number, version.basis.clone());
            }
            if let Some(offer) = offers.remove(&id) {
                if bases.contains_key(&offer.revision.number) {
                    return Err(ReportingError::Invalid);
                }
                bases.insert(offer.revision.number, offer);
            }
            let available = bases
                .get(&head.available.number)
                .filter(|basis| head.includes_offer(basis))
                .map_or_else(
                    || current.basis.revision.clone(),
                    |basis| basis.revision.clone(),
                );
            plan.active.insert(
                id,
                StoredReport {
                    id,
                    use_scope: UseScope::LongTerm,
                    current: head.current.clone(),
                    available_basis: available,
                    bodies,
                    bases,
                    disk: vec![],
                    generation: head.generation,
                },
            );
        }
        plan.detached_offers = offers;
        Ok(plan)
    }

    pub fn restore_candidate(
        &self,
        operation: RunId,
        plan: &PreparedReports,
        epochs: &Epochs,
        live: impl Fn() -> bool,
    ) -> Result<ReportRecoveryReceipt, ReportingError> {
        let allowed = || {
            live()
                && plan.versions.values().all(|entry| {
                    self.allowed(entry.body.revision.entity_id, &UseScope::LongTerm, epochs)
                        .is_ok()
                        && self
                            .validate_evidence(
                                &UseScope::LongTerm,
                                &version_evidence(&entry.body, &entry.basis),
                            )
                            .is_ok()
                })
                && plan.active.values().all(|row| {
                    self.validate_sources(&ReportEditor {
                        stored: row.clone(),
                    })
                    .is_ok()
                })
                && plan.detached_offers.iter().all(|(id, basis)| {
                    self.allowed(*id, &UseScope::LongTerm, epochs).is_ok()
                        && self
                            .validate_evidence(
                                &UseScope::LongTerm,
                                &basis_evidence(basis).collect::<Vec<_>>(),
                            )
                            .is_ok()
                })
        };
        if !allowed() {
            return Err(ReportingError::Incomplete);
        }
        let sequence = if plan.versions.is_empty() && plan.detached_offers.is_empty() {
            self.writer
                .memory_seq()
                .map_err(|_| ReportingError::Incomplete)?
        } else {
            let initial = plan
                .active
                .values()
                .map(|report| InitialRevision {
                    entity_key: format!("report:{}", report.id),
                    revision: report.generation,
                })
                .collect::<Vec<_>>();
            self.writer
                .restore_command(
                    &CommandSpec {
                        idempotency_key: format!("rpt:restore:{operation}"),
                        input_hash: report_input_hash(plan)?,
                        epochs: epochs.clone(),
                        compare_and_swap: vec![],
                    },
                    &initial,
                    || {
                        allowed()
                            .then_some(())
                            .ok_or_else(|| StorageError::Rejected("report_restore_revoked".into()))
                    },
                    |tx| plan.insert(tx),
                )
                .map_err(|_| ReportingError::Incomplete)?
                .memory_seq
        };
        let basis_versions = plan
            .versions
            .values()
            .map(|row| row.basis.revision.revision_id)
            .chain(
                plan.active
                    .values()
                    .flat_map(|row| row.bases.values().map(|basis| basis.revision.revision_id)),
            )
            .chain(
                plan.detached_offers
                    .values()
                    .map(|basis| basis.revision.revision_id),
            )
            .collect::<BTreeSet<_>>()
            .len();
        Ok(ReportRecoveryReceipt {
            reports: plan.active.len(),
            body_versions: plan.versions.len(),
            basis_versions,
            original_outputs: plan
                .versions
                .values()
                .map(|row| row.original_outputs.len())
                .sum(),
            sequence,
        })
    }

    pub(crate) fn project_recovered(
        &self,
        report: &mut ReportEditor,
        control: &ReportRecoveryControl,
    ) -> Result<(), ReportingError> {
        let row = &mut report.stored;
        let head = control
            .reports
            .get(&row.id)
            .ok_or(ReportingError::Incomplete)?;
        let edited = self.published_recovery && row.generation > head.generation;
        if row.current.number < head.current.number
            || (!edited || row.current.number == head.current.number) && row.current != head.current
            || !edited && row.generation != head.generation
        {
            return Err(ReportingError::Incomplete);
        }
        row.bodies.retain(|_, body| {
            row.bases.get(&body.basis.number).is_some_and(|basis| {
                head.versions
                    .get(&body.revision.revision_id)
                    .map_or(edited && body.revision.number > head.current.number, |proof| {
                        proof.matches(body, basis)
                    })
                    && self
                        .validate_evidence(&UseScope::LongTerm, &version_evidence(body, basis))
                        .is_ok()
            })
        });
        let current = row
            .bodies
            .get(&row.current.number)
            .ok_or(ReportingError::Incomplete)?;
        let offer = row.bases.get(&row.available_basis.number).filter(|basis| {
            (head.includes_offer(basis) || edited && basis.revision != head.available)
                && self
                    .validate_evidence(
                        &UseScope::LongTerm,
                        &basis_evidence(basis).collect::<Vec<_>>(),
                    )
                    .is_ok()
        });
        row.available_basis =
            offer.map_or_else(|| current.basis.clone(), |basis| basis.revision.clone());
        row.bases.retain(|_, basis| {
            basis.revision == row.available_basis
                || row.bodies.values().any(|body| body.basis == basis.revision)
        });
        row.disk.retain(|disk| {
            self.published_recovery
                && row.bodies.get(&disk.body_revision.number)
                    .is_some_and(|body| body.revision == disk.body_revision)
        });
        Ok(())
    }

    pub fn recovered_report(
        &self,
        id: EntityId,
        epochs: &Epochs,
    ) -> Result<RecoveredReport, ReportingError> {
        let control = self.recovery.as_ref().ok_or(ReportingError::Incomplete)?;
        let expected_available_basis = control
            .reports
            .get(&id)
            .ok_or(ReportingError::Incomplete)?
            .available
            .clone();
        let report = self.load(id, &UseScope::LongTerm, epochs)?;
        let available_basis = self.recovered_available_basis(id, epochs)?;
        let current = self.recovered_revision(&report.current().revision, epochs)?;
        Ok(RecoveredReport {
            current,
            expected_available_basis,
            available_basis,
        })
    }

    pub fn recovered_available_basis(
        &self,
        id: EntityId,
        epochs: &Epochs,
    ) -> Result<Option<ReportBasisVersion>, ReportingError> {
        self.allowed(id, &UseScope::LongTerm, epochs)?;
        let control = self.recovery.as_ref().ok_or(ReportingError::Incomplete)?;
        let head = control.reports.get(&id).ok_or(ReportingError::Incomplete)?;
        let found = if let Ok(report) = self.raw(id, &UseScope::LongTerm) {
            report.stored.bases.get(&head.available.number).cloned()
        } else {
            let rows = self
                .reader
                .query(|db| {
                    db.query_map(
                        "SELECT basis_json FROM rpt_recovered_offers WHERE report_id=?1",
                        [id.to_string()],
                        |row| row.get::<_, String>(0),
                    )
                })
                .map_err(|_| ReportingError::Incomplete)?;
            rows.first()
                .map(|raw| serde_json::from_str(raw).map_err(|_| ReportingError::Invalid))
                .transpose()?
        };
        self.allowed(id, &UseScope::LongTerm, epochs)?;
        Ok(found.filter(|basis| {
            head.includes_offer(basis)
                && self
                    .validate_evidence(
                        &UseScope::LongTerm,
                        &basis_evidence(basis).collect::<Vec<_>>(),
                    )
                    .is_ok()
        }))
    }

    pub fn recovered_revision(
        &self,
        revision: &RevisionRef,
        epochs: &Epochs,
    ) -> Result<RecoveredReportRevision, ReportingError> {
        let id = revision.entity_id;
        self.allowed(id, &UseScope::LongTerm, epochs)?;
        let control = self.recovery.as_ref().ok_or(ReportingError::Incomplete)?;
        let proof = control
            .reports
            .get(&id)
            .and_then(|head| head.versions.get(&revision.revision_id))
            .ok_or(ReportingError::Incomplete)?;
        let (history, outputs) = self.reader.query(|db| db.query_row(
            "SELECT history_json,outputs_json FROM rpt_recovered_versions WHERE revision_id=?1 AND report_id=?2",
            params![revision.revision_id.to_string(), id.to_string()],
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?)),
        )).map_err(|_| ReportingError::Incomplete)?;
        let (body, basis) = if let Some(history) = history {
            serde_json::from_str(&history).map_err(|_| ReportingError::Invalid)?
        } else {
            let report = self.raw(id, &UseScope::LongTerm)?;
            let body = report.version(revision)?;
            let basis = basis_for(&report.stored, body).ok_or(ReportingError::Incomplete)?;
            (body.clone(), basis.clone())
        };
        if body.revision != *revision || !proof.matches(&body, &basis) {
            return Err(ReportingError::Incomplete);
        }
        let mut original_outputs: Vec<ReportDiskVersion> =
            serde_json::from_str(&outputs).map_err(|_| ReportingError::Invalid)?;
        original_outputs
            .retain(|output| output.body_revision == *revision && proof.includes_output(output));
        self.validate_evidence(&UseScope::LongTerm, &version_evidence(&body, &basis))?;
        self.allowed(id, &UseScope::LongTerm, epochs)?;
        Ok(RecoveredReportRevision {
            body,
            basis,
            original_outputs,
        })
    }
}

impl PreparedReports {
    fn insert(&self, tx: &TxContext<'_>) -> memoweave_storage::Result<serde_json::Value> {
        for (id, report) in &self.active {
            tx.execute(
                "INSERT INTO rpt_documents VALUES(?1,?2,?3,?4)",
                params![
                    id.to_string(),
                    i64::try_from(report.generation).map_err(|_| StorageError::Conflict)?,
                    encoded(&UseScope::LongTerm)?,
                    encoded(report)?,
                ],
            )?;
        }
        for (revision, entry) in &self.versions {
            let id = entry.body.revision.entity_id;
            let detached = (!self.active.contains_key(&id))
                .then(|| encoded(&(&entry.body, &entry.basis)))
                .transpose()?;
            tx.execute(
                "INSERT INTO rpt_recovered_versions VALUES(?1,?2,?3,?4)",
                params![
                    revision.to_string(),
                    id.to_string(),
                    detached,
                    encoded(&entry.original_outputs)?,
                ],
            )?;
        }
        for (id, basis) in &self.detached_offers {
            tx.execute(
                "INSERT INTO rpt_recovered_offers VALUES(?1,?2)",
                params![id.to_string(), encoded(basis)?],
            )?;
        }
        tx.emit(
            "report.restore.committed",
            json!({"reports": self.active.len(), "versions": self.versions.len()}),
        )?;
        Ok(json!(true))
    }
}

fn encoded(value: &impl Serialize) -> memoweave_storage::Result<String> {
    serde_json::to_string(value).map_err(|_| StorageError::Conflict)
}
