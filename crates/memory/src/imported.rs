//! Imported text can suggest facts/mentions, never confirm people or adoption.
//! Uses the existing bitemporal claim/dependency/lifecycle owner, no shadow store.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::{EvidenceLocator, EvidenceRef};
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiteralField {
    pub field: String,
    pub value: String,
    pub quote: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ImportedItem {
    Fact {
        predicate: String,
        project_name: Option<String>,
        fields: Vec<LiteralField>,
    },
    EntityMention {
        entity_kind: EntityKind,
        name: String,
        quote: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportedExtraction {
    pub schema_version: u32,
    pub items: Vec<ImportedItem>,
}
impl ImportedExtraction {
    pub fn schema() -> serde_json::Value {
        serde_json::to_value(schemars::schema_for!(Self))
            .expect("static extraction schema serializes")
    }
    pub fn validate_shape(&self) -> Result<(), MemoryError> {
        if self.schema_version != 1
            || self.items.len() > 24
            || serde_json::to_vec(self)
                .map_err(|_| MemoryError::Invalid)?
                .len()
                > 60000
        {
            return Err(MemoryError::Invalid);
        }
        let label = |s: &str, max: usize| {
            !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
        };
        for item in &self.items {
            match item {
                ImportedItem::Fact {
                    predicate,
                    project_name,
                    fields,
                } => {
                    if predicate.is_empty()
                        || predicate.len() > 96
                        || !predicate.as_bytes()[0].is_ascii_lowercase()
                        || !predicate.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.'
                        })
                        || predicate.starts_with("mention.")
                        || predicate.starts_with("rule.")
                        || fields.is_empty()
                        || fields.len() > 12
                        || project_name.as_ref().is_some_and(|n| !label(n, 256))
                    {
                        return Err(MemoryError::Invalid);
                    }
                    let mut keys = BTreeSet::new();
                    for field in fields {
                        if !label(&field.field, 64)
                            || !label(&field.value, 4096)
                            || field.quote.trim().is_empty()
                            || field.quote.len() > 16384
                            || !keys.insert(&field.field)
                        {
                            return Err(MemoryError::Invalid);
                        }
                    }
                }
                ImportedItem::EntityMention { name, quote, .. } => {
                    if !label(name, 256) || quote.trim().is_empty() || quote.len() > 16384 {
                        return Err(MemoryError::Invalid);
                    }
                }
            }
        }
        Ok(())
    }
}
/// Native source snapshot. It is intentionally not Deserialize: model output
/// cannot select source IDs, scope, epochs, quoted-unit bounds or producer IDs.
pub struct ImportedInput {
    pub reference: EvidenceRef,
    pub text: String,
    pub use_scope: UseScope,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedReceipt {
    pub facts: u32,
    pub entity_mentions: u32,
    pub conflicts: u32,
    pub already_present: u32,
    pub ambiguous_projects: u32,
    pub revisions: Vec<RevisionRef>,
}
fn stable_id(value: &impl Serialize) -> Result<RunId, MemoryError> {
    let digest = Sha256::digest(serde_json::to_vec(value).map_err(|_| MemoryError::Invalid)?);
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 15) | 0x80;
    bytes[8] = (bytes[8] & 63) | 0x80;
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    serde_json::from_value(json!(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )))
    .map_err(|_| MemoryError::Invalid)
}
fn quote_ref(input: &ImportedInput, quote: &str) -> Result<EvidenceRef, MemoryError> {
    let EvidenceLocator::Text {
        unit, start_char, ..
    } = &input.reference.locator
    else {
        return Err(MemoryError::Invalid);
    };
    let mut found = input.text.match_indices(quote);
    let Some((offset, _)) = found.next() else {
        return Err(MemoryError::Unsupported("quote".into()));
    };
    if quote.is_empty() || found.next().is_some() {
        return Err(MemoryError::Unsupported("ambiguous_quote".into()));
    }
    let start = start_char
        .checked_add(
            u32::try_from(input.text[..offset].chars().count())
                .map_err(|_| MemoryError::Invalid)?,
        )
        .ok_or(MemoryError::Invalid)?;
    let end = start
        .checked_add(u32::try_from(quote.chars().count()).map_err(|_| MemoryError::Invalid)?)
        .ok_or(MemoryError::Invalid)?;
    Ok(EvidenceRef {
        source: input.reference.source.clone(),
        source_revision: input.reference.source_revision.clone(),
        locator: EvidenceLocator::Text {
            unit: unit.clone(),
            start_char: start,
            end_char: end,
        },
    })
}
type ImportedPlan = (RunId, ClaimBody, Vec<FieldWitness>, bool);

impl MemoryRepository {
    fn imported_existing(
        &self,
        id: RunId,
        body: &ClaimBody,
    ) -> Result<Option<ClaimRevision>, MemoryError> {
        let revision = if let UseScope::RunOnly { run_id } = body.use_scope {
            self.ephemeral
                .lock()
                .map_err(|_| MemoryError::Unavailable)?
                .get(&run_id)
                .and_then(|rows| {
                    rows.iter()
                        .find(|r| r.operation.as_ref().is_some_and(|(p, _)| *p == id))
                        .map(|r| r.claim.revision.clone())
                })
        } else {
            self.reader
                .query(|c| {
                    c.query_map(
                        "SELECT revision_json FROM mem_proposal_commits WHERE proposal_id=?1",
                        [id.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(|_| MemoryError::Unavailable)?
                .first()
                .map(|raw| serde_json::from_str(raw).map_err(|_| MemoryError::Invalid))
                .transpose()?
        };
        let Some(revision) = revision else {
            return Ok(None);
        };
        let old = self.read_fact(&revision, &body.use_scope, false)?.claim;
        if old.body.predicate != body.predicate
            || old.body.fields != body.fields
            || old.body.project != body.project
            || old.body.subject != body.subject
            || old.body.evidence != body.evidence
            || old.body.origin != AssertionOrigin::ModelSuggestion
            || old.body.confirmed_by_user
        {
            return Err(MemoryError::Conflict);
        }
        Ok(Some(old))
    }
    fn imported_plan(
        &self,
        input: &ImportedInput,
        extraction: &ImportedExtraction,
        model_identity: &str,
        live: &dyn Fn() -> bool,
    ) -> Result<(ImportedReceipt, Vec<ImportedPlan>), MemoryError> {
        extraction.validate_shape()?;
        input.epochs.validate().map_err(|_| MemoryError::Invalid)?;
        if !live()
            || input.text.is_empty()
            || input.text.len() > 32768
            || model_identity.is_empty()
            || model_identity.len() > 256
        {
            return Err(MemoryError::Unavailable);
        }
        let resolved = self
            .evidence
            .resolve(&input.reference, &input.use_scope)
            .map_err(|_| MemoryError::Unavailable)?;
        if resolved.current_revision != input.reference.source_revision
            || resolved.exact_text.as_ref() != Some(&input.text)
            || !matches!(
                resolved.source_kind,
                SourceKind::ImportedDocument
                    | SourceKind::ImportedImage
                    | SourceKind::ImportedAudio
            )
        {
            return Err(MemoryError::Unavailable);
        }
        let mut receipt = ImportedReceipt {
            facts: 0,
            entity_mentions: 0,
            conflicts: 0,
            already_present: 0,
            ambiguous_projects: 0,
            revisions: vec![],
        };
        let mut plans = vec![];
        let mut unique = BTreeSet::new();
        for item in &extraction.items {
            let (mut fields, mut witnesses) = (BTreeMap::new(), vec![]);
            let mut project = None;
            let (predicate, mention) = match item {
                ImportedItem::Fact {
                    predicate,
                    project_name,
                    fields: values,
                } => {
                    for value in values {
                        let reference = quote_ref(input, &value.quote)?;
                        let witness = FieldWitness {
                            field: value.field.clone(),
                            evidence: reference,
                            exact_quote: value.quote.clone(),
                            literal_value: Some(value.value.clone()),
                        };
                        let actual = self
                            .evidence
                            .resolve(&witness.evidence, &input.use_scope)
                            .map_err(|_| MemoryError::Unavailable)?;
                        if !crate::proposal_gate::semantic(
                            &value.field,
                            &json!(value.value),
                            &witness,
                            &actual,
                        ) {
                            return Err(MemoryError::Unsupported(value.field.clone()));
                        }
                        fields.insert(value.field.clone(), json!(value.value));
                        witnesses.push(witness);
                    }
                    if let Some(name) = project_name {
                        if !witnesses.iter().all(|w| w.exact_quote.contains(name)) {
                            return Err(MemoryError::Unsupported("project_name".into()));
                        }
                        // No catalog reuse in R1; ambiguous/existing names do not
                        // create or merge entities. The fact remains provisional.
                        if input.use_scope == UseScope::LongTerm {
                            let existing = self
                                .find_entities(name, None)?
                                .into_iter()
                                .filter(|e| e.entity.kind == EntityKind::Project)
                                .collect::<Vec<_>>();
                            if existing.len() == 1 {
                                project = Some(existing[0].entity.id);
                            } else if existing.len() > 1 {
                                receipt.ambiguous_projects += 1;
                            }
                        }
                        if !fields.contains_key("project_name") {
                            let first = witnesses.first().ok_or(MemoryError::Invalid)?.clone();
                            fields.insert("project_name".into(), json!(name));
                            witnesses.push(FieldWitness {
                                field: "project_name".into(),
                                literal_value: Some(name.clone()),
                                ..first
                            });
                        } else if fields["project_name"] != json!(name) {
                            return Err(MemoryError::Invalid);
                        }
                    }
                    (predicate.clone(), false)
                }
                ImportedItem::EntityMention {
                    entity_kind,
                    name,
                    quote,
                } => {
                    if !quote.contains(name) {
                        return Err(MemoryError::Unsupported("name".into()));
                    }
                    fields.insert("name".into(), json!(name));
                    witnesses.push(FieldWitness {
                        field: "name".into(),
                        evidence: quote_ref(input, quote)?,
                        exact_quote: quote.clone(),
                        literal_value: Some(name.clone()),
                    });
                    (
                        format!(
                            "mention.{}",
                            serde_json::to_value(entity_kind)
                                .map_err(|_| MemoryError::Invalid)?
                                .as_str()
                                .ok_or(MemoryError::Invalid)?
                        ),
                        true,
                    )
                }
            };
            witnesses.sort_by(|a, b| a.field.cmp(&b.field));
            let evidence = witnesses
                .iter()
                .map(|w| w.evidence.clone())
                .fold(vec![], |mut a, e| {
                    if !a.contains(&e) {
                        a.push(e);
                    }
                    a
                });
            let body = ClaimBody {
                subject: None,
                project,
                predicate,
                fields,
                valid: BusinessValidity::Unknown {
                    reason: "Imported text does not establish business validity or final adoption."
                        .into(),
                },
                origin: AssertionOrigin::ModelSuggestion,
                confirmed_by_user: false,
                confidence: None,
                verifications: vec![],
                evidence,
                use_scope: input.use_scope.clone(),
            };
            body.validate()?;
            let id = stable_id(&("mem-imported-v1", model_identity, &body, &witnesses))?;
            if unique.insert(id) {
                plans.push((id, body, witnesses, mention));
            }
        }
        if !live() {
            return Err(MemoryError::Unavailable);
        }
        Ok((receipt, plans))
    }
    /// Read-only preflight for model repair. It shares adoption's exact quote,
    /// literal, source revision and entity gates and never writes a candidate.
    pub fn validate_imported(
        &self,
        input: &ImportedInput,
        extraction: &ImportedExtraction,
        model_identity: &str,
        live: &dyn Fn() -> bool,
    ) -> Result<(), MemoryError> {
        self.imported_plan(input, extraction, model_identity, live)
            .map(|_| ())
    }
    /// Candidate adoption always keeps canonical entities/user facts intact.
    /// Idempotency spans retries and epoch changes while the source stays current.
    pub fn adopt_imported(
        &self,
        input: &ImportedInput,
        extraction: &ImportedExtraction,
        model_identity: &str,
        known_at: TimeMark,
        live: &dyn Fn() -> bool,
    ) -> Result<ImportedReceipt, MemoryError> {
        known_at.validate().map_err(|_| MemoryError::Invalid)?;
        let (mut receipt, plans) = self.imported_plan(input, extraction, model_identity, live)?;
        for (id, body, witnesses, mention) in plans {
            if !live() {
                return Err(MemoryError::Unavailable);
            }
            if let Some(old) = self.imported_existing(id, &body)? {
                receipt.already_present += 1;
                receipt.revisions.push(old.revision);
                continue;
            }
            let mut targets = vec![];
            if !mention {
                let facts = self.query(&MemoryQuery {
                    project: body.project,
                    subject: None,
                    predicate: Some(body.predicate.clone()),
                    valid_at: known_at.clone(),
                    known_at: known_at.clone(),
                    include_unknown: true,
                    use_scope: body.use_scope.clone(),
                    limit: 128,
                })?;
                if facts.len() < 128 {
                    for fact in facts {
                        let old = &fact.claim.body;
                        let anchor = body.project.is_some()
                            || ["project_name", "subject_name", "object_name", "term"]
                                .iter()
                                .any(|k| {
                                    body.fields.get(*k).is_some_and(|v| {
                                        v.as_str().is_some_and(|s| !s.is_empty())
                                            && old.fields.get(*k) == Some(v)
                                    })
                                });
                        let protected_difference = body.fields.iter().any(|(k, v)| {
                            old.fields.get(k).is_some_and(|old_value| old_value != v)
                                && (old.confirmed_by_user
                                    || fact
                                        .claim
                                        .field_states
                                        .get(k)
                                        .is_some_and(|s| s.confirmed_by_user))
                        });
                        if anchor
                            && old.project == body.project
                            && old.subject == body.subject
                            && protected_difference
                            && !targets.contains(&fact.head_revision)
                        {
                            targets.push(fact.head_revision);
                        }
                    }
                }
            }
            let expected = (targets.len() == 1).then(|| targets[0].clone());
            let kind = if expected.is_some() {
                ProposalKind::Conflict
            } else {
                ProposalKind::Add
            };
            let result = self.submit_model_guarded(
                MemoryProposal {
                    schema_version: 1,
                    proposal_id: id,
                    kind: kind.clone(),
                    expected_revision: expected,
                    corrects: None,
                    candidate: body,
                    witnesses,
                    input_revisions: vec![input.reference.source_revision.clone()],
                    epochs: input.epochs.clone(),
                    producer_identity: model_identity.into(),
                },
                model_identity,
                known_at.clone(),
                live,
            )?;
            if mention {
                receipt.entity_mentions += 1;
            } else {
                receipt.facts += 1;
            }
            if kind == ProposalKind::Conflict {
                receipt.conflicts += 1;
            }
            receipt.revisions.push(result.revision);
        }
        if !live() {
            return Err(MemoryError::Unavailable);
        }
        Ok(receipt)
    }
}
