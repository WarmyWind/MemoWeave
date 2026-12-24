use crate::ProcedureError;
use memoweave_domain::*;
use memoweave_ingestion::{EvidenceRef, EvidenceResolver};
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProcedureState {
    Candidate,
    AwaitingReview,
    Confirmed,
    NeedsRevalidation,
    Disabled,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParameterType {
    Text,
    Entity,
    Period,
    DocumentVersion,
    FileReference,
    Audience,
    Integer,
    Decimal,
    Boolean,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParameterDefinition {
    pub key: String,
    pub label: String,
    pub value_type: ParameterType,
    pub required: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MethodScope {
    pub project: Option<EntityId>,
    pub audience: Option<String>,
    pub purpose: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MethodStep {
    pub key: String,
    pub instruction: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub verification: String,
    pub evidence: Vec<EvidenceRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MethodCondition {
    pub key: String,
    pub description: String,
    pub evidence: Vec<EvidenceRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MethodException {
    pub condition: String,
    pub response: String,
    pub reason: Option<String>,
    pub evidence: Vec<EvidenceRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VersionConstraint {
    pub component: String,
    pub version: String,
    pub evidence: Vec<EvidenceRef>,
}
/// A model can propose knowledge, never a confirmed state or execution scope.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcedureDraft {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub title: String,
    pub scope: MethodScope,
    pub parameters: Vec<ParameterDefinition>,
    pub steps: Vec<MethodStep>,
    pub prerequisites: Vec<MethodCondition>,
    pub exceptions: Vec<MethodException>,
    pub versions: Vec<VersionConstraint>,
    pub unknowns: Vec<String>,
    pub use_scope: UseScope,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Procedure {
    pub revision: RevisionRef,
    pub state: ProcedureState,
    pub draft: ProcedureDraft,
    pub updated_at: TimeMark,
    pub confirmation: Option<MethodConfirmation>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MethodConfirmation {
    pub reference: EvidenceRef,
    pub at_revision: RevisionRef,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ParameterValue {
    Text { value: String },
    Entity { value: EntityId },
    Period { value: TimeRange },
    DocumentVersion { value: RevisionRef },
    FileReference { value: EvidenceRef },
    Audience { value: String },
    Integer { value: i32 },
    Decimal { value: String },
    Boolean { value: bool },
}
impl ParameterValue {
    pub fn value_type(&self) -> ParameterType {
        match self {
            Self::Text { .. } => ParameterType::Text,
            Self::Entity { .. } => ParameterType::Entity,
            Self::Period { .. } => ParameterType::Period,
            Self::DocumentVersion { .. } => ParameterType::DocumentVersion,
            Self::FileReference { .. } => ParameterType::FileReference,
            Self::Audience { .. } => ParameterType::Audience,
            Self::Integer { .. } => ParameterType::Integer,
            Self::Decimal { .. } => ParameterType::Decimal,
            Self::Boolean { .. } => ParameterType::Boolean,
        }
    }
    pub fn validate(&self) -> Result<(), ProcedureError> {
        let valid = match self {
            Self::Text { value } => text(value, 4096),
            Self::Audience { value } => text(value, 256),
            Self::Period { value } => value.validate().is_ok(),
            Self::DocumentVersion { value } => value.number > 0 && value.number <= MAX_WIRE_INTEGER,
            Self::FileReference { value } => value.validate().is_ok(),
            Self::Decimal { value } => {
                let raw = value.strip_prefix('-').unwrap_or(value);
                let parts = raw.split('.').collect::<Vec<_>>();
                value.len() <= 64
                    && parts.len() <= 2
                    && parts
                        .iter()
                        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            }
            _ => true,
        };
        if valid {
            Ok(())
        } else {
            Err(ProcedureError::Invalid)
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoundParameter {
    pub key: String,
    pub value: ParameterValue,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApplicabilityState {
    Applicable,
    NeedsClarification,
    NeedsRevalidation,
    Unavailable,
}
/// This contains no read/write roots, native tool handles or outbound grants.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Applicability {
    pub procedure: RevisionRef,
    pub state: ApplicabilityState,
    pub parameters: Vec<BoundParameter>,
    pub missing: Vec<String>,
    pub exceptions: Vec<String>,
    pub unknowns: Vec<String>,
    pub checked_at: TimeMark,
}
fn text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.contains('\0')
}
fn identifier(value: &str) -> bool {
    text(value, 64)
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
fn evidence(references: &[EvidenceRef]) -> bool {
    !references.is_empty()
        && references.len() <= 16
        && references.iter().all(|e| e.validate().is_ok())
}
impl ProcedureDraft {
    pub fn validate(&self) -> Result<(), ProcedureError> {
        self.validate_structure(true)
    }
    pub(crate) fn validate_explanation(&self) -> Result<(), ProcedureError> {
        if !self.references().is_empty() {
            return Err(ProcedureError::Invalid);
        }
        self.validate_structure(false)?;
        let variables = self
            .parameters
            .iter()
            .filter(|p| p.required)
            .map(|p| BoundParameter {
                key: p.key.clone(),
                value: ParameterValue::Text {
                    value: p.key.clone(),
                },
            })
            .collect::<Vec<_>>();
        for step in &self.steps {
            crate::render_instruction(&step.instruction, &variables)
                .map_err(|_| ProcedureError::Invalid)?;
        }
        let unique_versions = self
            .versions
            .iter()
            .map(|v| &v.component)
            .collect::<BTreeSet<_>>();
        if unique_versions.len() != self.versions.len() {
            return Err(ProcedureError::Invalid);
        }
        Ok(())
    }
    fn validate_structure(&self, require_evidence: bool) -> Result<(), ProcedureError> {
        if self.schema_version != 1
            || !text(&self.title, 256)
            || !text(&self.scope.purpose, 1024)
            || self.scope.audience.as_ref().is_some_and(|a| !text(a, 256))
            || self.parameters.len() > 32
            || self.steps.is_empty()
            || self.steps.len() > 64
            || self.prerequisites.len() > 32
            || self.exceptions.len() > 32
            || self.versions.len() > 32
            || self.unknowns.len() > 32
            || self.unknowns.iter().any(|s| !text(s, 1024))
        {
            return Err(ProcedureError::Invalid);
        }
        let mut defined = BTreeSet::new();
        for p in &self.parameters {
            if !identifier(&p.key) || !text(&p.label, 256) || !defined.insert(p.key.as_str()) {
                return Err(ProcedureError::Invalid);
            }
        }
        let mut steps = BTreeSet::new();
        for step in &self.steps {
            if !identifier(&step.key)
                || !steps.insert(&step.key)
                || !text(&step.instruction, 4096)
                || !text(&step.verification, 2048)
                || (require_evidence && !evidence(&step.evidence))
                || step.inputs.len() > 32
                || step.outputs.len() > 32
                || step.inputs.iter().any(|k| !defined.contains(k.as_str()))
            {
                return Err(ProcedureError::Invalid);
            }
            let mut inputs = BTreeSet::new();
            if step.inputs.iter().any(|k| !inputs.insert(k)) {
                return Err(ProcedureError::Invalid);
            }
            for output in &step.outputs {
                if !identifier(output) || !defined.insert(output.as_str()) {
                    return Err(ProcedureError::Invalid);
                }
            }
        }
        let mut conditions = BTreeSet::new();
        for p in &self.prerequisites {
            if !identifier(&p.key)
                || !conditions.insert(&p.key)
                || !text(&p.description, 2048)
                || (require_evidence && !evidence(&p.evidence))
            {
                return Err(ProcedureError::Invalid);
            }
        }
        for e in &self.exceptions {
            if !text(&e.condition, 2048)
                || !text(&e.response, 2048)
                || e.reason.as_ref().is_some_and(|r| !text(r, 2048))
                || (require_evidence && !evidence(&e.evidence))
            {
                return Err(ProcedureError::Invalid);
            }
        }
        for v in &self.versions {
            if !text(&v.component, 128)
                || !text(&v.version, 128)
                || (require_evidence && !evidence(&v.evidence))
            {
                return Err(ProcedureError::Invalid);
            }
        }
        Ok(())
    }
    pub(crate) fn attach_explanation(&mut self, proof: &EvidenceRef) {
        for references in self
            .steps
            .iter_mut()
            .map(|r| &mut r.evidence)
            .chain(self.prerequisites.iter_mut().map(|r| &mut r.evidence))
            .chain(self.exceptions.iter_mut().map(|r| &mut r.evidence))
            .chain(self.versions.iter_mut().map(|r| &mut r.evidence))
        {
            references.push(proof.clone());
        }
    }
    pub fn references(&self) -> Vec<&EvidenceRef> {
        self.steps
            .iter()
            .flat_map(|s| &s.evidence)
            .chain(self.prerequisites.iter().flat_map(|s| &s.evidence))
            .chain(self.exceptions.iter().flat_map(|s| &s.evidence))
            .chain(self.versions.iter().flat_map(|s| &s.evidence))
            .collect()
    }
    pub fn validate_sources(&self, resolver: &dyn EvidenceResolver) -> Result<(), ProcedureError> {
        self.validate()?;
        let mut checked = BTreeSet::new();
        for reference in self.references() {
            if !checked
                .insert(serde_json::to_string(reference).map_err(|_| ProcedureError::Invalid)?)
            {
                continue;
            }
            let resolved = resolver
                .resolve(reference, &self.use_scope)
                .map_err(|_| ProcedureError::Unavailable)?;
            if resolved.current_revision != reference.source_revision
                || resolved.exact_text.is_none()
            {
                return Err(ProcedureError::Stale);
            }
        }
        Ok(())
    }
}
impl Procedure {
    pub fn candidate(draft: ProcedureDraft, at: TimeMark) -> Result<Self, ProcedureError> {
        draft.validate()?;
        at.validate().map_err(|_| ProcedureError::Invalid)?;
        Ok(Self {
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            state: ProcedureState::Candidate,
            draft,
            updated_at: at,
            confirmation: None,
        })
    }
    /// An explanation requests review; observation count is never an input.
    pub fn request_review(
        &mut self,
        expected: &RevisionRef,
        at: TimeMark,
    ) -> Result<(), ProcedureError> {
        if self.state != ProcedureState::Candidate {
            return Err(ProcedureError::Invalid);
        }
        self.advance(expected, at)?;
        self.state = ProcedureState::AwaitingReview;
        Ok(())
    }
    fn advance(&mut self, expected: &RevisionRef, at: TimeMark) -> Result<(), ProcedureError> {
        if expected != &self.revision {
            return Err(ProcedureError::Stale);
        }
        if self.revision.number >= MAX_WIRE_INTEGER
            || at.validate().is_err()
            || at.utc < self.updated_at.utc
        {
            return Err(ProcedureError::Invalid);
        }
        self.revision = RevisionRef {
            entity_id: self.revision.entity_id,
            revision_id: RevisionId::new(),
            number: self.revision.number + 1,
        };
        self.updated_at = at;
        Ok(())
    }
    pub fn confirmation_text(&self) -> String {
        self.challenge(&self.revision)
    }
    fn challenge(&self, revision: &RevisionRef) -> String {
        let hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&self.draft).expect("serializable method draft"))
        );
        serde_json::json!({"action":"confirm_method_knowledge","revision":revision,"definition_sha256":hash,"use_scope":self.draft.use_scope}).to_string()
    }
    /// Deserialization is not admission. Persistence and reuse callers must
    /// validate this state against current source permission and exact proof.
    pub fn validate(&self, resolver: &dyn EvidenceResolver) -> Result<(), ProcedureError> {
        self.draft.validate_sources(resolver)?;
        if self.revision.number == 0
            || self.revision.number > MAX_WIRE_INTEGER
            || self.updated_at.validate().is_err()
        {
            return Err(ProcedureError::Invalid);
        }
        match (&self.state, &self.confirmation) {
            (ProcedureState::Confirmed, Some(binding)) => {
                if binding.at_revision.entity_id != self.revision.entity_id
                    || binding.at_revision.number.checked_add(1) != Some(self.revision.number)
                {
                    return Err(ProcedureError::Invalid);
                }
                let resolved = resolver
                    .resolve(&binding.reference, &self.draft.use_scope)
                    .map_err(|_| ProcedureError::Unavailable)?;
                if resolved.source_kind != SourceKind::UserCorrection
                    || resolved.current_revision != binding.reference.source_revision
                    || resolved.exact_text.as_deref()
                        != Some(self.challenge(&binding.at_revision).as_str())
                {
                    return Err(ProcedureError::ConfirmationRequired);
                }
            }
            (ProcedureState::Confirmed, None) => return Err(ProcedureError::ConfirmationRequired),
            (_, Some(_)) => return Err(ProcedureError::Invalid),
            _ => {}
        }
        Ok(())
    }
    pub fn confirm(
        &mut self,
        expected: &RevisionRef,
        reference: EvidenceRef,
        resolver: &dyn EvidenceResolver,
        at: TimeMark,
    ) -> Result<(), ProcedureError> {
        if !matches!(
            self.state,
            ProcedureState::Candidate
                | ProcedureState::AwaitingReview
                | ProcedureState::NeedsRevalidation
        ) {
            return Err(ProcedureError::Invalid);
        }
        self.draft.validate_sources(resolver)?;
        let resolved = resolver
            .resolve(&reference, &self.draft.use_scope)
            .map_err(|_| ProcedureError::ConfirmationRequired)?;
        if resolved.source_kind != SourceKind::UserCorrection
            || resolved.current_revision != reference.source_revision
            || resolved.exact_text.as_deref() != Some(self.confirmation_text().as_str())
        {
            return Err(ProcedureError::ConfirmationRequired);
        }
        self.advance(expected, at)?;
        self.state = ProcedureState::Confirmed;
        self.confirmation = Some(MethodConfirmation {
            reference,
            at_revision: expected.clone(),
        });
        Ok(())
    }
    pub fn require_revalidation(
        &mut self,
        expected: &RevisionRef,
        at: TimeMark,
    ) -> Result<(), ProcedureError> {
        if self.state == ProcedureState::Disabled {
            return Err(ProcedureError::Invalid);
        }
        self.advance(expected, at)?;
        self.state = ProcedureState::NeedsRevalidation;
        self.confirmation = None;
        Ok(())
    }
    pub fn disable(&mut self, expected: &RevisionRef, at: TimeMark) -> Result<(), ProcedureError> {
        self.advance(expected, at)?;
        self.state = ProcedureState::Disabled;
        self.confirmation = None;
        Ok(())
    }
}
