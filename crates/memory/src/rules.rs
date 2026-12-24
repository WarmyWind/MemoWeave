//! Explicit scoped learning reuses MEM's bitemporal, source-owned revisions.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::EvidenceRef;
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
pub const RULE_PREDICATE: &str = "memory.scoped_rule";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MeaningScope {
    General,
    Scoped {
        project: Option<EntityId>,
        organization: Option<EntityId>,
        person: Option<EntityId>,
        audience: Option<String>,
    },
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RuleContext {
    pub project: Option<EntityId>,
    pub organization: Option<EntityId>,
    pub person: Option<EntityId>,
    pub audience: Option<String>,
    pub task_type: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuleValue {
    Term {
        expression: String,
        meaning: String,
    },
    Preference {
        key: String,
        instruction: String,
        condition: String,
        task_type: Option<String>,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LearningIntent {
    ThisRun,
    RememberDefinition,
    ExplicitFuturePreference,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuleUpdate {
    Set,
    Correct,
    BusinessChange,
    Undo { applied: RevisionRef },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleWrite {
    pub operation: RunId,
    pub expected_revision: Option<RevisionRef>,
    pub update: RuleUpdate,
    pub scope: MeaningScope,
    pub value: RuleValue,
    pub intent: LearningIntent,
    pub enabled: bool,
    pub valid: BusinessValidity,
    pub known_at: TimeMark,
    pub use_scope: UseScope,
    pub epochs: Epochs,
}
impl RuleWrite {
    /// The trusted user intent/source registry binds this complete command.
    /// An imported document or model-proposed preference is not confirmation.
    pub fn confirmation(&self) -> Result<String, MemoryError> {
        serde_json::to_string(&json!({"action":"confirm_scoped_memory_rule","command":self}))
            .map_err(|_| MemoryError::Invalid)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopedRuleView {
    pub fact: FactView,
    pub command: RuleWrite,
    pub specificity: u32,
}
impl MeaningScope {
    pub fn project(&self) -> Option<EntityId> {
        match self {
            Self::Scoped { project, .. } => *project,
            _ => None,
        }
    }
    pub fn person(&self) -> Option<EntityId> {
        match self {
            Self::Scoped { person, .. } => *person,
            _ => None,
        }
    }
    pub fn specificity(&self) -> u32 {
        match self {
            Self::General => 0,
            Self::Scoped {
                project,
                organization,
                person,
                audience,
            } => {
                u32::from(project.is_some()) * 4
                    + u32::from(organization.is_some()) * 2
                    + u32::from(person.is_some()) * 8
                    + u32::from(audience.is_some())
            }
        }
    }
    fn context(&self) -> RuleContext {
        match self {
            Self::General => RuleContext::default(),
            Self::Scoped {
                project,
                organization,
                person,
                audience,
            } => RuleContext {
                project: *project,
                organization: *organization,
                person: *person,
                audience: audience.clone(),
                task_type: None,
            },
        }
    }
}
impl MemoryRepository {
    fn check_rule_context(&self, c: &RuleContext) -> Result<(), MemoryError> {
        for (id, kind) in [
            (c.project, EntityKind::Project),
            (c.organization, EntityKind::Organization),
            (c.person, EntityKind::Person),
        ] {
            if let Some(id) = id
                && self.resolve_entity(id)?.entity.kind != kind
            {
                return Err(MemoryError::Invalid);
            }
        }
        if c.audience
            .iter()
            .chain(c.task_type.iter())
            .any(|s| s.trim() != s || s.is_empty() || s.len() > 256)
        {
            return Err(MemoryError::Invalid);
        }
        Ok(())
    }
    fn scope_applies(&self, scope: &MeaningScope, context: &RuleContext) -> bool {
        let s = scope.context();
        [
            (s.project, context.project),
            (s.organization, context.organization),
            (s.person, context.person),
        ]
        .into_iter()
        .all(|(wanted, actual)| {
            wanted.is_none_or(|w| {
                actual.is_some_and(|a| {
                    self.resolve_entity(w)
                        .ok()
                        .zip(self.resolve_entity(a).ok())
                        .is_some_and(|(w, a)| w.entity.id == a.entity.id)
                })
            })
        }) && s
            .audience
            .as_ref()
            .is_none_or(|a| context.audience.as_ref() == Some(a))
    }
    fn check_rule_write(&self, c: &RuleWrite) -> Result<(), MemoryError> {
        c.known_at.validate().map_err(|_| MemoryError::Invalid)?;
        c.epochs.validate().map_err(|_| MemoryError::Invalid)?;
        self.check_rule_context(&c.scope.context())?;
        if matches!(
            &c.scope,
            MeaningScope::Scoped {
                project: None,
                organization: None,
                person: None,
                audience: None
            }
        ) {
            return Err(MemoryError::Invalid);
        }
        let valid_intent = matches!(
            (&c.value, &c.intent, &c.use_scope),
            (_, LearningIntent::ThisRun, UseScope::RunOnly { .. })
                | (
                    RuleValue::Term { .. },
                    LearningIntent::RememberDefinition,
                    UseScope::LongTerm
                )
                | (
                    RuleValue::Preference { .. },
                    LearningIntent::ExplicitFuturePreference,
                    UseScope::LongTerm,
                )
        );
        if !valid_intent {
            return Err(MemoryError::ReviewRequired);
        }
        let strings = match &c.value {
            RuleValue::Term {
                expression,
                meaning,
            } => vec![expression, meaning],
            RuleValue::Preference {
                key,
                instruction,
                condition,
                task_type,
            } => {
                if task_type
                    .as_ref()
                    .is_some_and(|s| s.trim() != s || s.is_empty() || s.len() > 256)
                {
                    return Err(MemoryError::Invalid);
                }
                if condition.trim().is_empty() {
                    return Err(MemoryError::Invalid);
                }
                vec![key, instruction, condition]
            }
        };
        if strings
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 8192)
        {
            return Err(MemoryError::Invalid);
        }
        if c.expected_revision.is_none() != matches!(c.update, RuleUpdate::Set) {
            return Err(MemoryError::Invalid);
        }
        Ok(())
    }
    pub fn read_rule(
        &self,
        revision: &RevisionRef,
        scope: &UseScope,
        historical: bool,
    ) -> Result<ScopedRuleView, MemoryError> {
        let fact = self.read_fact(revision, scope, historical)?;
        if fact.claim.body.predicate != RULE_PREDICATE
            || fact.claim.body.origin != AssertionOrigin::UserStatement
            || !fact.claim.body.confirmed_by_user
        {
            return Err(MemoryError::Unavailable);
        }
        let command: RuleWrite = serde_json::from_value(
            fact.claim
                .body
                .fields
                .get("rule")
                .cloned()
                .ok_or(MemoryError::Invalid)?,
        )
        .map_err(|_| MemoryError::Invalid)?;
        self.check_rule_write(&command)?;
        if command.scope.project() != fact.claim.body.project
            || command.scope.person() != fact.claim.body.subject
            || command.valid != fact.claim.body.valid
            || command.use_scope != *scope
            || command.known_at != fact.claim.known_from
        {
            return Err(MemoryError::Unavailable);
        }
        let expected = command.confirmation()?;
        if !fact.claim.body.evidence.iter().any(|e| {
            self.evidence.resolve(e, scope).is_ok_and(|r| {
                r.source_kind == SourceKind::UserCorrection
                    && r.exact_text.as_deref() == Some(&expected)
            })
        }) {
            return Err(MemoryError::Unavailable);
        }
        let specificity = command.scope.specificity();
        Ok(ScopedRuleView {
            fact,
            command,
            specificity,
        })
    }
    pub fn write_rule(
        &self,
        command: RuleWrite,
        confirmation: EvidenceRef,
    ) -> Result<ScopedRuleView, MemoryError> {
        self.write_rule_guarded(command, confirmation, &|| true)
    }
    pub fn write_rule_guarded(
        &self,
        command: RuleWrite,
        confirmation: EvidenceRef,
        guard: &dyn Fn() -> bool,
    ) -> Result<ScopedRuleView, MemoryError> {
        if !guard() {
            return Err(MemoryError::Unavailable);
        }
        self.check_rule_write(&command)?;
        let expected = command.confirmation()?;
        if !self
            .evidence
            .resolve(&confirmation, &command.use_scope)
            .is_ok_and(|r| {
                r.source_kind == SourceKind::UserCorrection
                    && r.current_revision == confirmation.source_revision
                    && r.exact_text.as_deref() == Some(&expected)
            })
        {
            return Err(MemoryError::Unavailable);
        }
        if let Some(revision) = &command.expected_revision {
            let old = self.read_rule(revision, &command.use_scope, false)?;
            // An old revision cannot silently undo a later independent edit.
            // A byte-identical retry is handled by confirm_user's durable key.
            if let RuleUpdate::Undo { applied } = &command.update {
                if applied != revision {
                    return Err(MemoryError::Invalid);
                }
                let before = old
                    .fact
                    .claim
                    .supersedes
                    .as_ref()
                    .map(|r| self.read_rule(r, &command.use_scope, true))
                    .transpose()?;
                let restored = before.as_ref().map(|r| &r.command).unwrap_or(&old.command);
                if command.scope != restored.scope
                    || command.value != restored.value
                    || command.intent != restored.intent
                    || command.valid != restored.valid
                    || command.enabled != before.as_ref().is_some_and(|r| r.command.enabled)
                {
                    return Err(MemoryError::Invalid);
                }
            }
        }
        let kind = match command.update {
            RuleUpdate::Set => ProposalKind::Add,
            RuleUpdate::BusinessChange => ProposalKind::BusinessChange,
            _ => ProposalKind::CorrectObservation,
        };
        let candidate = ClaimBody {
            subject: command.scope.person(),
            project: command.scope.project(),
            predicate: RULE_PREDICATE.into(),
            fields: BTreeMap::from([(
                "rule".into(),
                serde_json::to_value(&command).map_err(|_| MemoryError::Invalid)?,
            )]),
            valid: command.valid.clone(),
            origin: AssertionOrigin::UserStatement,
            confirmed_by_user: true,
            confidence: None,
            verifications: vec![],
            evidence: vec![confirmation.clone()],
            use_scope: command.use_scope.clone(),
        };
        let claim = self.confirm_user_guarded(
            MemoryProposal {
                schema_version: 1,
                proposal_id: command.operation,
                kind,
                expected_revision: command.expected_revision.clone(),
                corrects: None,
                candidate,
                witnesses: vec![FieldWitness {
                    field: "rule".into(),
                    evidence: confirmation.clone(),
                    exact_quote: expected,
                    literal_value: None,
                }],
                input_revisions: vec![confirmation.source_revision],
                epochs: command.epochs.clone(),
                producer_identity: "user-interface".into(),
            },
            command.known_at,
            guard,
        )?;
        self.read_rule(&claim.revision, &claim.body.use_scope, false)
    }
    pub fn applicable_rules(
        &self,
        context: &RuleContext,
        valid_at: TimeMark,
        known_at: TimeMark,
        scope: &UseScope,
    ) -> Result<Vec<ScopedRuleView>, MemoryError> {
        self.check_rule_context(context)?;
        let query = MemoryQuery {
            project: None,
            subject: None,
            predicate: Some(RULE_PREDICATE.into()),
            valid_at,
            known_at,
            include_unknown: false,
            use_scope: scope.clone(),
            limit: 1000,
        };
        let mut out = vec![];
        for set in self.snapshot_claims(&query)? {
            let stored = self.load(&set.primary, scope)?;
            if stored.claim.body.origin != AssertionOrigin::UserStatement
                || !stored.claim.body.confirmed_by_user
            {
                continue;
            }
            let command: RuleWrite = serde_json::from_value(
                stored
                    .claim
                    .body
                    .fields
                    .get("rule")
                    .cloned()
                    .ok_or(MemoryError::Invalid)?,
            )
            .map_err(|_| MemoryError::Invalid)?;
            if !self.scope_applies(&command.scope, context) {
                continue;
            }
            if let RuleValue::Preference {
                task_type: Some(task_type),
                ..
            } = &command.value
                && context.task_type.as_ref() != Some(task_type)
            {
                continue;
            }
            // Unavailable scoped evidence must not silently promote a generic meaning.
            let rule = self.read_rule(&set.primary, scope, false)?;
            if rule.fact.head_revision != set.head_revision {
                return Err(MemoryError::Conflict);
            }
            if rule.command.enabled {
                out.push(rule);
            }
        }
        out.sort_by(|a, b| {
            b.specificity.cmp(&a.specificity).then_with(|| {
                a.fact
                    .claim
                    .revision
                    .entity_id
                    .cmp(&b.fact.claim.revision.entity_id)
            })
        });
        Ok(out)
    }
    pub fn preview_rule_undo(
        &self,
        applied: &RevisionRef,
        scope: &UseScope,
        known_at: TimeMark,
        epochs: Epochs,
    ) -> Result<RuleWrite, MemoryError> {
        if self.head_revision(applied.entity_id, scope)? != *applied {
            return Err(MemoryError::Conflict);
        }
        let changed = self.read_rule(applied, scope, false)?;
        let before = changed
            .fact
            .claim
            .supersedes
            .as_ref()
            .map(|r| self.read_rule(r, scope, true))
            .transpose()?;
        let mut command = before
            .as_ref()
            .map(|r| r.command.clone())
            .unwrap_or(changed.command);
        command.operation = RunId::new();
        command.expected_revision = Some(applied.clone());
        command.update = RuleUpdate::Undo {
            applied: applied.clone(),
        };
        command.enabled = before.as_ref().is_some_and(|r| r.command.enabled);
        command.known_at = known_at;
        command.epochs = epochs;
        Ok(command)
    }
}
