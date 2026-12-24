//! Root owns the explicit EXE→ING→UND→TSK composition; no module accesses another module's tables.
use memoweave_domain::*;
use memoweave_execution::{handoff::*, *};
use memoweave_ingestion::*;
use memoweave_memory::{Entity, EntityKind, MemoryRepository, VerificationScope};
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::ProtectedDocument;
use memoweave_understanding::{
    contributions::*, episodes::ObservationInput, outcomes::*, work_threads::EpisodeStore, *,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedProof {
    artifact: EntityId,
    owner: Option<EntityId>,
    #[serde(default)]
    sha256:Option<String>,
    #[serde(default)]
    native_input_binding_sha256:Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preparation_turn: Option<RunId>,
    evidence: EvidenceRef,
    scope: UseScope,
    #[serde(default)]
    dependencies: Vec<EvidenceRef>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ReportedProof {
    actor: Option<EntityId>,
    extent: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum SavedProofDocument {
    V2 {
        schema_version: u32,
        proofs: BTreeMap<String, SavedProof>,
        reported: BTreeMap<String, ReportedProof>,
    },
    Legacy(BTreeMap<String, SavedProof>),
}
thread_local!{static COPY_READ_DEPTH:std::cell::Cell<usize>=const {std::cell::Cell::new(0)};}
pub struct SavedProofRegistry {
    document: ProtectedDocument,
    proofs: Mutex<BTreeMap<String, SavedProof>>,
    temporary: Mutex<BTreeMap<RunId, BTreeMap<String, SavedProof>>>,
    validated_inputs:Mutex<BTreeMap<String,crate::saved_copy_inputs::SavedCopyInputs>>,
    reported: Mutex<BTreeMap<String, ReportedProof>>,
}
impl SavedProofRegistry {
    pub(crate) fn preparation_copy(
        &self,
        action: RunId,
        sources: &SourceStore,
    ) -> Result<(RunId, EvidenceRef), ExecutionError> {
        let proof = self.proofs.lock().map_err(|_| ExecutionError::Persistence)?
            .get(&action.to_string()).cloned().ok_or(ExecutionError::Unavailable)?;
        let turn = proof.preparation_turn.ok_or(ExecutionError::Unavailable)?;
        let source = sources.current(&proof.evidence.source, &UseScope::LongTerm).map_err(fail)?;
        if proof.scope != UseScope::LongTerm
            || proof.evidence.source_revision != source.revision
            || !self.readable(&source, sources)
        {
            return Err(ExecutionError::Stale);
        }
        Ok((turn, proof.evidence))
    }
    /// Non-content metadata of native, independently written files. The actual
    /// user files are outside managed deletion; this does not read or delete them.
    pub(crate) fn independent_copy_metadata(&self)->Result<Vec<(EntityId,Vec<SourceRef>)>,ExecutionError>{
        let rows=self.proofs.lock().map_err(|_|ExecutionError::Persistence)?;
        let by_source=rows.values().map(|p|(p.evidence.source.idempotency_key(),p)).collect::<BTreeMap<_,_>>();
        let mut copies=Vec::new();
        for proof in rows.values().filter(|p|p.scope==UseScope::LongTerm){
            let mut pending=vec![proof.evidence.source.clone()];
            pending.extend(proof.dependencies.iter().map(|r|r.source.clone()));
            let mut sources=BTreeMap::new();
            while let Some(source)=pending.pop(){
                let key=source.idempotency_key();if sources.contains_key(&key){continue}
                if sources.len()>=1024{return Err(ExecutionError::Persistence)}
                if let Some(parent)=by_source.get(&key){pending.extend(parent.dependencies.iter().map(|r|r.source.clone()));}
                sources.insert(key,source);
            }
            copies.push((proof.artifact,sources.into_values().collect()));
        }
        Ok(copies)
    }
    /// Only independent native copies may inherit disclosure from every live
    /// original. A file/hash, root-wide consent or opaque UUID alone is not enough.
    pub(crate) fn allows_derived_route(&self,record:&SourceRecord,sources:&SourceStore,allowed:&dyn Fn(&SourceRecord)->bool)->bool{
        if record.kind!=SourceKind::AgentArtifact||record.use_scope!=UseScope::LongTerm
            ||record.resource.channel!=Channel::File||record.resource.id!=format!("managed-artifact:{}",record.revision.entity_id){return false}
        let proof=self.proofs.lock().ok().and_then(|rows|rows.get(&record.source.stream_id.to_string()).cloned());
        let Some(proof)=proof else{return false};
        if !self.readable(record,sources){return false}
        let cached=self.validated_inputs.lock().ok().and_then(|rows|rows.get(&record.source.idempotency_key()).cloned());
        if let Some(inputs)=cached{return inputs.has_original()&&inputs.current(sources,&|copy|self.readable(copy,sources),allowed)}
        // Walk the protected input closure, not the output itself: resolving the
        // output would invoke its binary gate and repeatedly resolve this same
        // proof. Pins retain decoded input only for this call; gates still run.
        let mut pins=Vec::new();let mut seen=std::collections::BTreeSet::new();
        for input in &proof.dependencies{
            if seen.len()>=8{break}
            if seen.insert(input.source.idempotency_key())
                &&sources.current(&input.source,&proof.scope).is_ok_and(|r|r.kind!=SourceKind::AgentArtifact){
                // Capacity is shared with outer operation pins. An unavailable
                // optimization falls back to the ordinary proof checks below.
                if let Ok(pin)=sources.read_snapshot(&input.source,&input.source_revision,&proof.scope){pins.push(pin)}
            }
        }
        if !self.readable(record,sources){return false}
        let mut inputs=Vec::new();
        for dependency in &proof.dependencies{
            let Ok(closure)=sources.evidence_inputs(dependency,&proof.scope,63)else{return false};
            for input in closure{
                if !inputs.iter().any(|old:&SourceEvidenceInput|old.reference==input.reference&&old.stored_scope==input.stored_scope){inputs.push(input)}
                if inputs.len()>63{return false}
            }
        }
        let mut originals=0;
        for input in inputs {
            let Ok(current)=sources.current(&input.reference.source,&input.stored_scope)else{return false};
            if current.revision!=input.reference.source_revision{return false}
            if current.kind==SourceKind::AgentArtifact {if !self.readable(&current,sources){return false}}
            else {originals+=1;if !allowed(&current){return false}}
        }
        originals>0
    }
    pub(crate) fn readable(&self,record:&SourceRecord,sources:&SourceStore)->bool{
        let depth=COPY_READ_DEPTH.with(|d|{let n=d.get();if n>=16{None}else{d.set(n+1);Some(n)}});
        let Some(previous)=depth else{return false};
        struct Reset(usize);impl Drop for Reset{fn drop(&mut self){COPY_READ_DEPTH.with(|d|d.set(self.0));}}let _reset=Reset(previous);
        let key=record.source.stream_id.to_string();
        let proof=match record.use_scope {
            UseScope::LongTerm=>self.proofs.lock().ok().and_then(|r|r.get(&key).cloned()),
            UseScope::RunOnly {run_id}=>self.temporary.lock().ok().and_then(|r|r.get(&run_id).and_then(|r|r.get(&key).cloned()))
        };
        let Some(p)=proof else{return false};
        if p.evidence.source!=record.source||p.scope!=record.use_scope||p.artifact!=record.revision.entity_id
            ||p.sha256.as_deref()!=Some(record.content_sha256.as_str())||p.dependencies.is_empty(){return false}
        if p.scope==UseScope::LongTerm{
            let cached=self.validated_inputs.lock().ok().and_then(|rows|rows.get(&record.source.idempotency_key()).cloned());
            if let Some(inputs)=cached{return inputs.current(sources,&|copy|self.readable(copy,sources),&|_|true)}
        }
        let mut pins=Vec::new();let mut seen=std::collections::BTreeSet::new();
        for input in &p.dependencies{
            if seen.len()>=8{break}
            if seen.insert(input.source.idempotency_key())
                &&sources.current(&input.source,&p.scope).is_ok_and(|r|r.kind!=SourceKind::AgentArtifact)
                &&let Ok(pin)=sources.read_snapshot(&input.source,&input.source_revision,&p.scope){pins.push(pin)}
        }
        if !p.dependencies.iter().all(|r|sources.resolve_dependency(r,&p.scope).is_ok_and(|v|v.current_revision==r.source_revision)){return false}
        if p.scope==UseScope::LongTerm{
            let Some(inputs)=crate::saved_copy_inputs::SavedCopyInputs::capture(sources,&p.dependencies,&p.scope)else{return false};
            if !inputs.current(sources,&|copy|self.readable(copy,sources),&|_|true){return false}
            if let Ok(mut rows)=self.validated_inputs.lock()&&rows.len()<10000{rows.insert(record.source.idempotency_key(),inputs);}
        }
        true
    }
    /// Root combines this with its ordinary lifecycle binary gate. Managed copies cannot expose
    /// withdrawn input text through raw DOCX/MD bytes after excerpt projections were invalidated.
    pub fn binary_gate(
        self: &Arc<Self>,
        sources: std::sync::Weak<SourceStore>,
        ordinary: SourceBinaryGate,
    ) -> SourceBinaryGate {
        let proofs = self.clone();
        Arc::new(move |record| {
            if !ordinary(record) {
                return false;
            }
            if record.kind != SourceKind::AgentArtifact {
                return true;
            }
            let Some(sources) = sources.upgrade() else {
                return false;
            };
            proofs.readable(record,&sources)
        })
    }
    pub fn open(document: ProtectedDocument) -> Result<Arc<Self>, ExecutionError> {
        let (proofs, reported) = match document.read().map_err(|_| ExecutionError::Persistence)? {
            Some(raw) => match serde_json::from_slice::<SavedProofDocument>(&raw)
                .map_err(|_| ExecutionError::Persistence)?
            {
                SavedProofDocument::V2 {
                    proofs, reported, ..
                } => (proofs, reported),
                SavedProofDocument::Legacy(proofs) => (proofs, BTreeMap::new()),
            },
            None => (BTreeMap::new(), BTreeMap::new()),
        };
        Ok(Arc::new(Self {
            document,
            proofs: Mutex::new(proofs),
            temporary: Mutex::new(BTreeMap::new()),
            validated_inputs: Mutex::new(BTreeMap::new()),
            reported: Mutex::new(reported),
        }))
    }
    fn persist_locked(
        &self,
        proofs: &BTreeMap<String, SavedProof>,
        reported: &BTreeMap<String, ReportedProof>,
    ) -> Result<(), ExecutionError> {
        let raw = if reported.is_empty() {
            serde_json::to_vec(proofs)
        } else {
            serde_json::to_vec(&SavedProofDocument::V2 {
                schema_version: 2,
                proofs: proofs.clone(),
                reported: reported.clone(),
            })
        }
        .map_err(|_| ExecutionError::Persistence)?;
        self.document
            .write(&raw)
            .map_err(|_| ExecutionError::Persistence)
    }
    fn record(&self, proof: SavedProof) -> Result<(), ExecutionError> {
        if let UseScope::RunOnly { run_id } = proof.scope {
            let mut temporary = self
                .temporary
                .lock()
                .map_err(|_| ExecutionError::Persistence)?;
            let rows = temporary.entry(run_id).or_default();
            let key = proof.artifact.to_string();
            if let Some(old) = rows.get(&key) {
                return if old.evidence == proof.evidence
                    && old.owner == proof.owner
                    && old.dependencies == proof.dependencies
                    && old.sha256 == proof.sha256
                    && old.native_input_binding_sha256 == proof.native_input_binding_sha256
                    && old.preparation_turn.is_none_or(|turn| Some(turn) == proof.preparation_turn)
                {
                    Ok(())
                } else {
                    Err(ExecutionError::Stale)
                };
            }
            if rows.len() >= 128 {
                return Err(ExecutionError::Persistence);
            }
            rows.insert(key, proof);
            return Ok(());
        }
        let mut proofs = self
            .proofs
            .lock()
            .map_err(|_| ExecutionError::Persistence)?;
        let key = proof.artifact.to_string();
        if let Some(old) = proofs.get(&key) {
            return if old.evidence == proof.evidence
                && old.owner == proof.owner
                && old.scope == proof.scope
                && old.dependencies == proof.dependencies
                && old.sha256 == proof.sha256
                && old.native_input_binding_sha256 == proof.native_input_binding_sha256
                && old.preparation_turn.is_none_or(|turn| Some(turn) == proof.preparation_turn)
            {
                Ok(())
            } else {
                Err(ExecutionError::Stale)
            };
        }
        if proofs.len() >= 10000 {
            return Err(ExecutionError::Persistence);
        }
        proofs.insert(key.clone(), proof);
        let reported = self
            .reported
            .lock()
            .map_err(|_| ExecutionError::Persistence)?;
        let saved = self.persist_locked(&proofs, &reported);
        if saved.is_err() {
            proofs.remove(&key);
        }
        saved
    }
    pub(crate) fn register_reported(&self, action: RunId, actor: Option<EntityId>, extent: String) {
        let key = action.to_string();
        let entry = ReportedProof { actor, extent };
        if let Ok(proofs) = self.proofs.lock()
            && let Ok(mut slot) = self.reported.lock()
        {
            if slot.contains_key(&key) {
                return;
            }
            if slot.len() >= 10000 && !slot.contains_key(&key) {
                return;
            }
            let previous = slot.insert(key.clone(), entry);
            if self.persist_locked(&proofs, &slot).is_err() {
                if let Some(old) = previous {
                    slot.insert(key, old);
                } else {
                    slot.remove(&key);
                }
            }
        }
    }
    #[allow(dead_code)]
    pub(crate) fn clear_reported(&self, action: RunId) {
        let key = action.to_string();
        if let Ok(proofs) = self.proofs.lock()
            && let Ok(mut slot) = self.reported.lock()
            && let Some(old) = slot.remove(&key)
            && self.persist_locked(&proofs, &slot).is_err()
        {
            slot.insert(key, old);
        }
    }
    pub fn authority(self: &Arc<Self>) -> OutcomeAuthority {
        let registry = self.clone();
        Arc::new(move |command| {
            if command.proposal.model_generated
                && command.proposal.level == EvidenceLevel::Reported
                && command.proposal.claimed_receipt.is_none()
                && command.proposal.use_scope == UseScope::LongTerm
                && !matches!(
                    command.proposal.origin,
                    ObservationOrigin::ToolReceipt | ObservationOrigin::UserConfirmation
                )
                && let Ok(slot) = registry.reported.lock()
                && let Some(entry) = slot.get(&command.logical_action.to_string()).cloned()
            {
                return Ok(OutcomeFacts {
                    activity: OutcomeActivity::Reported,
                    actor: entry.actor,
                    participation: Participation::Unknown,
                    creator: CreationOrigin::Unknown,
                    extent: entry.extent,
                });
            }
            let proof = match command.proposal.use_scope {
                UseScope::LongTerm => registry
                    .proofs
                    .lock()
                    .map_err(|_| UnderstandingError::Unavailable)?
                    .get(&command.logical_action.to_string())
                    .cloned(),
                UseScope::RunOnly { run_id } => registry
                    .temporary
                    .lock()
                    .map_err(|_| UnderstandingError::Unavailable)?
                    .get(&run_id)
                    .and_then(|rows| rows.get(&command.logical_action.to_string()).cloned()),
            }
            .ok_or(UnderstandingError::UnsupportedVerification)?;
            if command.proposal.use_scope != proof.scope
                || command.proposal.claimed_receipt != Some(command.logical_action)
                || command.proposal.evidence.len() != 1
                || command.proposal.evidence[0].reference != proof.evidence
            {
                return Err(UnderstandingError::UnsupportedVerification);
            }
            Ok(OutcomeFacts {
                activity: OutcomeActivity::Artifact {
                    receipt: RegisteredReceipt {
                        id: command.logical_action,
                        scope: VerificationScope::DocumentReadBack,
                        evidence: proof.evidence.clone(),
                    },
                },
                actor: proof.owner,
                participation: Participation::DraftCreation,
                creator: CreationOrigin::Agent,
                extent: "按用户目标新建草稿并独立回读；仅此文件及其草稿阶段".into(),
            })
        })
    }
    pub fn end_run(&self, run: RunId) -> Result<(), ExecutionError> {
        self.temporary
            .lock()
            .map_err(|_| ExecutionError::Persistence)?
            .remove(&run);
        Ok(())
    }
}
pub type RegistrationGate =
    Arc<dyn for<'a> Fn(&ArtifactRegistrationInput<'a>) -> bool + Send + Sync>;
pub struct ArtifactRegistrationServices {
    pub sources: Arc<SourceStore>,
    pub memory: Arc<MemoryRepository>,
    pub episodes: Arc<EpisodeStore>,
    pub outcomes: Arc<OutcomeStore>,
    pub tasks: Option<Arc<memoweave_tasks::TaskRepository>>,
    pub proofs: Arc<SavedProofRegistry>,
}
pub struct RootArtifactRegistrar {
    pub services: ArtifactRegistrationServices,
    pub device: DeviceId,
    pub owner: EntityId,
    pub gate: RegistrationGate,
    pub clock: ExecutionClock,
    edits: Mutex<()>,
}
impl RootArtifactRegistrar {
    pub fn new(
        services: ArtifactRegistrationServices,
        device: DeviceId,
        owner: EntityId,
        gate: RegistrationGate,
        clock: ExecutionClock,
    ) -> Self {
        Self {
            services,
            device,
            owner,
            gate,
            clock,
            edits: Mutex::new(()),
        }
    }
}
fn fail(_: impl std::fmt::Display) -> ExecutionError {
    ExecutionError::Persistence
}
impl ArtifactRegistrar for RootArtifactRegistrar {
    fn register(
        &self,
        input: ArtifactRegistrationInput<'_>,
        live: &dyn Fn() -> bool,
    ) -> Result<RegisteredPreparation, ExecutionError> {
        let allowed = || live() && (self.gate)(&input);
        if !allowed() || input.context.evidence.is_empty() {
            return Err(ExecutionError::Stale);
        }
        let _edit = self.edits.lock().map_err(fail)?;
        let receipt = input.proof.receipt();
        let seal=memoweave_execution::copy_proof::seal_inputs(input.context,&allowed).map_err(|_|ExecutionError::Stale)?;
        if format!("{:x}", Sha256::digest(input.bytes)) != receipt.sha256
            || input.bytes.len() as u64 != receipt.bytes
            || receipt.input_package != input.context.package_id
            || receipt.input_binding_sha256.as_deref()!=Some(seal.sha256())
        {
            return Err(ExecutionError::Invalid);
        }
        let source_ref = SourceRef {
            device_id: self.device,
            stream_id: StreamId::try_from(receipt.artifact.as_uuid()).map_err(fail)?,
            sequence: 1,
        };
        // A legacy receipt can still be inspected/opened by EXE, but it cannot supply a fabricated
        // original save time for a new work event. Root returns registration_pending instead.
        let at = receipt
            .created_at
            .clone()
            .ok_or(ExecutionError::Unavailable)?;
        let now = (self.clock)();
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let source = SourceRecord {
            schema_version: 1,
            source: source_ref,
            revision: RevisionRef {
                entity_id: receipt.artifact,
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: SourceKind::AgentArtifact,
            resource: Resource {
                channel: Channel::File,
                id: format!("managed-artifact:{}", receipt.artifact),
            },
            display_name: receipt.leaf_name.clone(),
            mime_type: match receipt.format {
                OutputFormat::Markdown => "text/markdown",
                OutputFormat::Docx => {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                }
            }
            .into(),
            content_sha256: receipt.sha256.clone(),
            content_bytes: receipt.bytes,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: at.clone() },
                captured_at: at,
                received_at: now.clone(),
                recorded_at: now,
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: if matches!(input.context.use_scope, UseScope::RunOnly { .. }) {
                ImportPurpose::ThisRun
            } else {
                ImportPurpose::Background
            },
            use_scope: input.context.use_scope.clone(),
            availability: SourceAvailability {
                raw: pending.clone(),
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: input.context.epochs.clone(),
        };
        let mut source = self
            .services
            .sources
            .accept(source, input.bytes)
            .map_err(fail)?;
        let payload = serde_json::json!({"artifact":receipt.artifact,"run":receipt.run,"context_package":input.context.package_id,"sha256":receipt.sha256,"kind":"verified_saved_copy"});
        let old = self
            .services
            .sources
            .view(&source.source, &source.use_scope)
            .map_err(fail)?;
        let mut units = Vec::new();
        match receipt.format {
            OutputFormat::Markdown => units.push(ParsedUnit {
                unit: DocumentUnit::Text,
                text: std::str::from_utf8(input.bytes).map_err(fail)?.into(),
                audio_range: None,
            }),
            OutputFormat::Docx => {
                let read = memoweave_reporting::readback_docx(input.bytes).map_err(fail)?;
                for (i, p) in read.paragraphs.into_iter().enumerate() {
                    units.push(ParsedUnit {
                        unit: DocumentUnit::DocxParagraph {
                            paragraph_zero_based: i as u32,
                        },
                        text: p.text,
                        audio_range: None,
                    })
                }
                for (t, table) in read.tables.into_iter().enumerate() {
                    for (r, row) in table.into_iter().enumerate() {
                        for (c, text) in row.into_iter().enumerate() {
                            units.push(ParsedUnit {
                                unit: DocumentUnit::DocxCell {
                                    table_zero_based: t as u32,
                                    row_zero_based: r as u32,
                                    column_zero_based: c as u32,
                                },
                                text,
                                audio_range: None,
                            })
                        }
                    }
                }
            }
        }
        let dependencies = input
            .context
            .evidence
            .iter()
            .map(|e| e.reference.clone())
            .collect::<Vec<_>>();
        if !old.extensions.iter().any(|e| {
            e.namespace == "OPS.preparation"
                && e.payload == payload
                && e.dependencies == dependencies
        }) {
            let view = RepresentationView {
                source: source.source.clone(),
                revision: source.revision.clone(),
                units,
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: vec![RepresentationExtension {
                    namespace: "OPS.preparation".into(),
                    schema_version: 1,
                    artifact: TextArtifact::Excerpt,
                    payload,
                    dependencies,
                }],
            };
            source = self
                .services
                .sources
                .publish_representation_checked(
                    &source.source,
                    &source.revision,
                    view,
                    false,
                    |_| allowed(),
                )
                .map_err(fail)?;
        }
        let view = self
            .services
            .sources
            .view(&source.source, &source.use_scope)
            .map_err(fail)?;
        let first = view
            .units
            .iter()
            .find(|u| !u.text.is_empty())
            .ok_or(ExecutionError::Invalid)?;
        let evidence = EvidenceRef {
            source: source.source.clone(),
            source_revision: source.revision.clone(),
            locator: EvidenceLocator::Text {
                unit: first.unit.clone(),
                start_char: 0,
                end_char: first.text.chars().count().min(128) as u32,
            },
        };
        let object = if matches!(source.use_scope, UseScope::RunOnly { .. }) {
            None
        } else {
            Some(match self.services.memory.entity(receipt.artifact) {
                Ok(entity) if entity.entity.kind == EntityKind::Artifact => entity.revision,
                Ok(_) => return Err(ExecutionError::Stale),
                Err(_) => {
                    self.services
                        .memory
                        .create_entity(
                            Entity {
                                id: receipt.artifact,
                                kind: EntityKind::Artifact,
                                name: receipt.leaf_name.clone(),
                                scope_project: input.context.project,
                                aliases: vec![],
                                redirected_to: None,
                            },
                            input.context.epochs.clone(),
                        )
                        .map_err(fail)?
                        .revision
                }
            })
        };
        let operation = JobId::try_from(receipt.artifact.as_uuid()).map_err(fail)?;
        let action = RunId::try_from(receipt.artifact.as_uuid()).map_err(fail)?;
        let episode = self
            .services
            .episodes
            .ingest(ObservationInput {
                operation_id: operation,
                producer_item: format!("artifact:{}", receipt.artifact),
                evidence: evidence.clone(),
                origin: ObservationOrigin::ToolReceipt,
                lane: "agent-output".into(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: source.use_scope.clone(),
                processing_epochs: input.context.epochs.clone(),
            })
            .map_err(fail)?;
        let actor=self.services.memory.entity_if_present(self.owner).ok().flatten().filter(|e|e.entity.kind==EntityKind::Person&&e.entity.redirected_to.is_none()).map(|e|e.entity.id);
        self.services.proofs.record(SavedProof {
            artifact: receipt.artifact,
            owner: actor,
            sha256:Some(receipt.sha256.clone()),
            native_input_binding_sha256:receipt.native_input_binding_sha256.clone(),
            preparation_turn: receipt.native_input_binding_sha256.as_ref().map(|_| input.context.query_id),
            evidence: evidence.clone(),
            scope: source.use_scope.clone(),
            dependencies: input
                .context
                .evidence
                .iter()
                .map(|e| e.reference.clone())
                .collect(),
        })?;
        if !allowed() {
            return Err(ExecutionError::Stale);
        }
        let event = self
            .services
            .outcomes
            .adopt(OutcomeCommand {
                operation,
                logical_action: action,
                proposal: WorkEventProposal {
                    schema_version: 1,
                    proposal_id: action,
                    episode_id: episode.episode_id,
                    thread_id: None,
                    project: input.context.project,
                    actor,
                    stage: WorkStage::SavedCopy,
                    level: EvidenceLevel::ToolVerified,
                    origin: ObservationOrigin::ToolReceipt,
                    model_generated: false,
                    contribution: Contribution::AgentAssisted,
                    evidence: vec![FieldEvidence {
                        field: "artifact".into(),
                        reference: evidence,
                        exact_quote: None,
                    }],
                    claimed_receipt: Some(action),
                    use_scope: source.use_scope.clone(),
                },
                object,
                links: vec![],
                epochs: input.context.epochs.clone(),
            })
            .map_err(fail)?;
        if !allowed() {
            return Err(ExecutionError::Stale);
        }
        let task = match &input.task {
            PreparationTask::Unlinked => PreparationTaskResult::Unlinked,
            PreparationTask::Linked {
                expected_revision, ..
            } => {
                if let Some(tasks) = &self.services.tasks {
                    let result = tasks.apply_outcome(
                        memoweave_tasks::TaskVerificationCommand {
                            operation: action,
                            task: expected_revision.clone(),
                            event: event.id,
                            binding_evidence: input
                                .context
                                .evidence
                                .iter()
                                .map(|e| e.reference.clone())
                                .collect(),
                            coverage: memoweave_tasks::CompletionCoverage::StageOnly,
                            use_scope: source.use_scope.clone(),
                            processing_epochs: input.context.epochs.clone(),
                        },
                        Arc::new(move |_, _, e| {
                            e.event.stage == WorkStage::SavedCopy
                                && e.event.level == EvidenceLevel::ToolVerified
                        }),
                    );
                    match result {
                        Ok(r) if r.state == memoweave_tasks::TaskState::AwaitingAcceptance => {
                            PreparationTaskResult::AwaitingAcceptance
                        }
                        Ok(_) => PreparationTaskResult::DraftAvailable,
                        Err(_) => PreparationTaskResult::UpdatePending,
                    }
                } else {
                    PreparationTaskResult::UpdatePending
                }
            }
        };
        Ok(RegisteredPreparation {
            artifact: receipt.artifact,
            source: source.source,
            source_revision: source.revision,
            saved_work_event: event.id,
            task,
        })
    }
}
