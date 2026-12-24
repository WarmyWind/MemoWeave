//! Body, fact-basis and exported bytes have separate versions. A model cannot
//! deserialize this editor into a verified document or silently overwrite edits.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::{EvidenceRef, EvidenceResolver};
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportCheckState {
    VerifiedFromBasis,
    NeedsRecheck,
    SourceWithdrawn,
}
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ReportOutputFormat {
    Markdown,
    Docx,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReportBodyVersion {
    pub revision: RevisionRef,
    pub basis: RevisionRef,
    pub ast: ReportAst,
    pub check_state: ReportCheckState,
    pub edited_by_user: bool,
    /// New revisions carry their current verification state into the copy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub output_notice: bool,
    pub use_scope: UseScope,
    pub dependencies: Vec<EvidenceRef>,
    pub at: TimeMark,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReportBasisVersion {
    pub revision: RevisionRef,
    pub sheet_sha256: String,
    pub facts: Vec<EvidenceFact>,
    #[serde(default)]
    pub remaining_sources: Vec<ReportSource>,
    #[serde(default)]
    pub recheck_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<ReportCoverage>,
    pub generated: GeneratedReport,
    pub at: TimeMark,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReportCoverage {
    pub period: TimeRange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<EntityId>,
    pub timezone: String,
    pub knowledge_as_of: TimeMark,
    pub business_as_of: TimeMark,
    pub candidate_count: u64,
    pub unknown_occurrence_count: u64,
}

impl From<&EvidenceSheet> for ReportCoverage {
    fn from(sheet: &EvidenceSheet) -> Self {
        let spec = sheet.spec();
        Self {
            period: spec.period.clone(),
            project: spec.project,
            timezone: spec.timezone.clone(),
            knowledge_as_of: spec.knowledge_as_of.clone(),
            business_as_of: spec.business_as_of.clone(),
            candidate_count: sheet.candidate_count(),
            unknown_occurrence_count: sheet.unknown_occurrence_count(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReportDiskVersion {
    pub artifact: EntityId,
    pub body_revision: RevisionRef,
    pub format: ReportOutputFormat,
    pub sha256: String,
    pub bytes: u64,
    pub verified_at: TimeMark,
}
/// Constructed only after Root's independent ArtifactStore read. Data/model
/// receipts cannot deserialize into this witness. RPT verifies the exact bytes.
pub struct ReportOutputReadback {
    pub(crate) disk: ReportDiskVersion,
}
impl ReportOutputReadback {
    pub fn from_root_readback(
        version: &ReportBodyVersion,
        format: ReportOutputFormat,
        artifact: EntityId,
        bytes: &[u8],
        at: TimeMark,
    ) -> Result<Self, ReportingError> {
        let rendered = render_version(version, format)?;
        if rendered.bytes != bytes || at.validate().is_err() {
            return Err(ReportingError::Rendering);
        }
        Ok(Self {
            disk: ReportDiskVersion {
                artifact,
                body_revision: version.revision.clone(),
                format,
                sha256: hash(bytes),
                bytes: bytes.len() as u64,
                verified_at: at,
            },
        })
    }
}
pub(crate) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn ast_hash(ast: &ReportAst) -> Result<String, ReportingError> {
    Ok(hash(
        &serde_json::to_vec(ast).map_err(|_| ReportingError::Invalid)?,
    ))
}
pub fn render_version(
    version: &ReportBodyVersion,
    format: ReportOutputFormat,
) -> Result<RenderedDocument, ReportingError> {
    let ast = output_ast(version);
    match format {
        ReportOutputFormat::Markdown => render_markdown(&ast),
        ReportOutputFormat::Docx => render_docx(&ast),
    }
}

pub fn output_ast(version: &ReportBodyVersion) -> Cow<'_, ReportAst> {
    let prefix = match (&version.check_state, version.output_notice) {
        (ReportCheckState::NeedsRecheck, true) => "待重核｜",
        (ReportCheckState::SourceWithdrawn, true) => "来源已撤回｜",
        _ => return Cow::Borrowed(&version.ast),
    };
    let mut ast = version.ast.clone();
    let mut limit = 4096 - prefix.len();
    if ast.title.len() > limit {
        while !ast.title.is_char_boundary(limit) {
            limit -= 1;
        }
        ast.title.truncate(limit);
    }
    ast.title.insert_str(0, prefix);
    Cow::Owned(ast)
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub(crate) struct StoredReport {
    pub id: EntityId,
    pub use_scope: UseScope,
    pub current: RevisionRef,
    pub available_basis: RevisionRef,
    pub bodies: BTreeMap<u64, ReportBodyVersion>,
    pub bases: BTreeMap<u64, ReportBasisVersion>,
    pub disk: Vec<ReportDiskVersion>,
    pub generation: u64,
}
#[derive(Clone)]
pub struct ReportEditor {
    pub(crate) stored: StoredReport,
}
impl ReportEditor {
    pub fn create(
        id: EntityId,
        engine: &ReportEngine,
        sheet: &EvidenceSheet,
        plan: &ReportPlan,
        at: TimeMark,
    ) -> Result<Self, ReportingError> {
        at.validate().map_err(|_| ReportingError::Invalid)?;
        let generated = engine.generate(sheet, plan)?;
        let basis = ReportBasisVersion {
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            sheet_sha256: sheet.sha256()?,
            facts: sheet.facts().to_vec(),
            remaining_sources: vec![],
            recheck_required: false,
            coverage: Some(sheet.into()),
            generated,
            at: at.clone(),
        };
        let revision = RevisionRef {
            entity_id: id,
            revision_id: RevisionId::new(),
            number: 1,
        };
        let body = ReportBodyVersion {
            revision: revision.clone(),
            basis: basis.revision.clone(),
            ast: basis.generated.ast.clone(),
            check_state: ReportCheckState::VerifiedFromBasis,
            edited_by_user: false,
            output_notice: false,
            use_scope: sheet.request.use_scope.clone(),
            dependencies: sheet
                .facts()
                .iter()
                .flat_map(|f| f.sources.iter().map(|s| s.reference.clone()))
                .collect(),
            at,
        };
        Ok(Self {
            stored: StoredReport {
                id,
                use_scope: sheet.request.use_scope.clone(),
                current: revision,
                available_basis: basis.revision.clone(),
                bodies: BTreeMap::from([(1, body)]),
                bases: BTreeMap::from([(1, basis)]),
                disk: vec![],
                generation: 1,
            },
        })
    }
    pub fn current(&self) -> &ReportBodyVersion {
        &self.stored.bodies[&self.stored.current.number]
    }
    pub fn version(&self, revision: &RevisionRef) -> Result<&ReportBodyVersion, ReportingError> {
        self.stored
            .bodies
            .get(&revision.number)
            .filter(|v| v.revision == *revision)
            .ok_or(ReportingError::Incomplete)
    }
    pub fn available_basis(&self) -> &ReportBasisVersion {
        &self.stored.bases[&self.stored.available_basis.number]
    }
    pub fn body_basis(&self) -> &ReportBasisVersion {
        &self.stored.bases[&self.current().basis.number]
    }
    pub fn has_new_facts(&self) -> bool {
        self.current().basis != self.stored.available_basis
    }
    pub fn disk_versions(&self) -> &[ReportDiskVersion] {
        &self.stored.disk
    }
    pub fn has_unexported_changes(&self, format: ReportOutputFormat) -> bool {
        !self
            .stored
            .disk
            .iter()
            .any(|v| v.body_revision == self.stored.current && v.format == format)
    }
    pub fn pending_formats(
        &self,
        revision: &RevisionRef,
        formats: &[ReportOutputFormat],
    ) -> Result<Vec<ReportOutputFormat>, ReportingError> {
        self.version(revision)?;
        if formats.len() > 2
            || formats
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != formats.len()
        {
            return Err(ReportingError::Invalid);
        }
        Ok(formats
            .iter()
            .filter(|f| {
                !self
                    .stored
                    .disk
                    .iter()
                    .any(|d| d.body_revision == *revision && d.format == **f)
            })
            .copied()
            .collect())
    }
    pub fn edit_confirmation(
        &self,
        expected: &RevisionRef,
        ast: &ReportAst,
    ) -> Result<String, ReportingError> {
        Ok(serde_json::json!({"action":"edit_report_body","expected":expected,"ast_sha256":ast_hash(ast)?,"use_scope":self.stored.use_scope}).to_string())
    }
    fn confirmation(
        &self,
        witness: &EvidenceRef,
        text: &str,
        resolver: &dyn EvidenceResolver,
    ) -> Result<(), ReportingError> {
        let e = resolver
            .resolve(witness, &self.stored.use_scope)
            .map_err(|_| ReportingError::Incomplete)?;
        if e.current_revision != witness.source_revision
            || e.source_kind != SourceKind::UserCorrection
            || e.exact_text.as_deref() != Some(text)
        {
            return Err(ReportingError::Invalid);
        }
        Ok(())
    }
    pub fn edit(
        &mut self,
        expected: &RevisionRef,
        ast: ReportAst,
        witness: EvidenceRef,
        resolver: &dyn EvidenceResolver,
        at: TimeMark,
    ) -> Result<RevisionRef, ReportingError> {
        if *expected != self.stored.current
            || expected.number >= MAX_WIRE_INTEGER
            || at.validate().is_err()
        {
            return Err(ReportingError::Incomplete);
        }
        ast.validate()?;
        self.confirmation(&witness, &self.edit_confirmation(expected, &ast)?, resolver)?;
        let old = self.current();
        let mut next = old.clone();
        next.revision = RevisionRef {
            entity_id: self.stored.id,
            revision_id: RevisionId::new(),
            number: expected.number + 1,
        };
        next.ast = ast;
        next.check_state = ReportCheckState::NeedsRecheck;
        next.edited_by_user = true;
        next.output_notice = true;
        next.at = at;
        if !next.dependencies.contains(&witness) {
            next.dependencies.push(witness)
        }
        self.stored.current = next.revision.clone();
        self.stored.bodies.insert(next.revision.number, next);
        Ok(self.stored.current.clone())
    }
    /// Offering new facts never mutates the current body, its badge or an edit.
    pub fn offer_basis(
        &mut self,
        engine: &ReportEngine,
        sheet: &EvidenceSheet,
        plan: &ReportPlan,
        at: TimeMark,
    ) -> Result<RevisionRef, ReportingError> {
        at.validate().map_err(|_| ReportingError::Invalid)?;
        if sheet.request.use_scope != self.stored.use_scope
            || self.stored.available_basis.number >= MAX_WIRE_INTEGER
        {
            return Err(ReportingError::Invalid);
        }
        let generated = engine.generate(sheet, plan)?;
        let sha = sheet.sha256()?;
        if self.available_basis().sheet_sha256 == sha {
            return Ok(self.stored.available_basis.clone());
        }
        let revision = RevisionRef {
            entity_id: self.stored.available_basis.entity_id,
            revision_id: RevisionId::new(),
            number: self.stored.available_basis.number + 1,
        };
        let basis = ReportBasisVersion {
            revision: revision.clone(),
            sheet_sha256: sha,
            facts: sheet.facts().to_vec(),
            remaining_sources: vec![],
            recheck_required: false,
            coverage: Some(sheet.into()),
            generated,
            at,
        };
        self.stored.bases.insert(revision.number, basis);
        self.stored.available_basis = revision.clone();
        Ok(revision)
    }
    pub fn regenerate_confirmation(&self) -> String {
        serde_json::json!({"action":"replace_report_body_from_basis","expected":self.stored.current,"basis":self.stored.available_basis,"use_scope":self.stored.use_scope}).to_string()
    }
    pub fn regenerate(
        &mut self,
        expected: &RevisionRef,
        witness: EvidenceRef,
        resolver: &dyn EvidenceResolver,
        at: TimeMark,
    ) -> Result<RevisionRef, ReportingError> {
        at.validate().map_err(|_| ReportingError::Invalid)?;
        if *expected != self.stored.current || expected.number >= MAX_WIRE_INTEGER {
            return Err(ReportingError::Incomplete);
        }
        self.confirmation(&witness, &self.regenerate_confirmation(), resolver)?;
        let basis = self.available_basis();
        let mut dependencies = basis
            .facts
            .iter()
            .flat_map(|f| f.sources.iter().map(|s| s.reference.clone()))
            .collect::<Vec<_>>();
        dependencies.extend(basis.remaining_sources.iter().map(|s| s.reference.clone()));
        dependencies.push(witness);
        let next = ReportBodyVersion {
            revision: RevisionRef {
                entity_id: self.stored.id,
                revision_id: RevisionId::new(),
                number: expected.number + 1,
            },
            basis: basis.revision.clone(),
            ast: basis.generated.ast.clone(),
            check_state: if basis.recheck_required {
                ReportCheckState::NeedsRecheck
            } else {
                ReportCheckState::VerifiedFromBasis
            },
            edited_by_user: false,
            output_notice: basis.recheck_required,
            use_scope: self.stored.use_scope.clone(),
            dependencies,
            at,
        };
        self.stored.current = next.revision.clone();
        self.stored.bodies.insert(next.revision.number, next);
        Ok(self.stored.current.clone())
    }
    pub fn accept_disk_readback(
        &mut self,
        proof: ReportOutputReadback,
    ) -> Result<(), ReportingError> {
        let expected = render_version(self.version(&proof.disk.body_revision)?, proof.disk.format)?;
        if hash(&expected.bytes) != proof.disk.sha256
            || expected.bytes.len() as u64 != proof.disk.bytes
        {
            return Err(ReportingError::Invalid);
        }
        if let Some(old) = self
            .stored
            .disk
            .iter()
            .find(|v| v.artifact == proof.disk.artifact)
        {
            if old.body_revision != proof.disk.body_revision
                || old.format != proof.disk.format
                || old.sha256 != proof.disk.sha256
                || old.bytes != proof.disk.bytes
            {
                return Err(ReportingError::Invalid);
            }
            return Ok(());
        }
        if self.stored.disk.len() >= 4096 {
            return Err(ReportingError::Invalid);
        }
        self.stored.disk.push(proof.disk);
        Ok(())
    }
    pub(crate) fn all_dependencies(&self) -> Vec<&EvidenceRef> {
        self.stored
            .bodies
            .values()
            .flat_map(|b| &b.dependencies)
            .chain(self.stored.bases.values().flat_map(basis_evidence))
            .collect()
    }
}

pub(crate) fn basis_evidence(basis: &ReportBasisVersion) -> impl Iterator<Item = &EvidenceRef> {
    basis
        .facts
        .iter()
        .flat_map(|fact| fact.sources.iter())
        .chain(&basis.remaining_sources)
        .map(|source| &source.reference)
}
