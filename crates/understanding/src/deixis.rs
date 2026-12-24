//! Deterministic selection over Core-supplied permitted object candidates.
use crate::{context::*, *};
use memoweave_domain::*;
use memoweave_ingestion::duplicates::CaptureOrigin;
use memoweave_ingestion::*;
use memoweave_policy::Channel;
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateTier {
    Explicit,
    RecentThread,
    Historical,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeixisCandidate {
    pub binding: ObjectBinding,
    pub tier: CandidateTier,
    pub seen: ContextInstant,
    pub evidence: Vec<EvidenceRef>,
    pub origin: CaptureOrigin,
    pub use_scope: UseScope,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeixisKind {
    Current,
    Recent,
    Explicit { object: EntityId },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeixisRequest {
    pub context: ContextRead,
    pub kind: DeixisKind,
    pub candidates: Vec<DeixisCandidate>,
}
pub type DeixisGate = Arc<dyn Fn(&DeixisCandidate, &DeixisRequest) -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeixisResult {
    pub context_revision: Option<RevisionRef>,
    pub selected: Option<ObjectBinding>,
    pub candidates: Vec<ObjectBinding>,
    pub requires_file_binding: bool,
    pub requires_refresh: bool,
    pub clarification: Option<String>,
    pub basis: String,
    pub adds_independent_support: bool,
}
fn binding_key(binding: &ObjectBinding) -> String {
    match binding {
        ObjectBinding::Bound {
            object_id, version, ..
        } => serde_json::to_string(&(object_id, version)).unwrap(),
        _ => serde_json::to_string(binding).unwrap(),
    }
}
fn usable(binding: &ObjectBinding) -> bool {
    match binding {
        ObjectBinding::Visible {
            label,
            window_resource,
            ..
        } => label.len() <= 2048 && window_resource.channel == Channel::Window,
        ObjectBinding::Bound {
            object_id,
            file_resource,
            version,
            ..
        } => {
            version.entity_id == *object_id
                && version.number > 0
                && version.number <= MAX_WIRE_INTEGER
                && file_resource.channel == Channel::File
        }
        _ => false,
    }
}
fn evidence_of(binding: &ObjectBinding) -> Option<&EvidenceRef> {
    match binding {
        ObjectBinding::Bound { evidence, .. } | ObjectBinding::Visible { evidence, .. } => {
            Some(evidence)
        }
        _ => None,
    }
}
impl ContextTracker {
    pub fn resolve_deixis(
        &self,
        request: &DeixisRequest,
        gate: &DeixisGate,
    ) -> Result<DeixisResult, UnderstandingError> {
        if request.candidates.len() > 128 {
            return Err(UnderstandingError::Invalid);
        }
        let view = self.read(&request.context)?;
        let mut result = DeixisResult {
            context_revision: view.as_ref().map(|v| v.snapshot.revision.clone()),
            selected: None,
            candidates: vec![],
            requires_file_binding: true,
            requires_refresh: false,
            clarification: None,
            basis: "no_permitted_object".into(),
            adds_independent_support: false,
        };
        if matches!(request.kind, DeixisKind::Current) {
            if let Some(view) = &view {
                if view.freshness == ContextFreshness::Current {
                    if let Some(binding) = &view.snapshot.current_object
                        && usable(binding)
                    {
                        result.selected = Some(binding.clone());
                        result.basis = "fresh_current_object".into();
                    }
                } else {
                    result.requires_refresh = true;
                    result.basis = "refresh_current_foreground".into();
                }
            } else {
                result.requires_refresh = true;
            }
        }
        let now = self.now();
        let mut historical = vec![];
        for candidate in &request.candidates {
            if candidate.use_scope != request.context.use_scope
                || candidate.epochs != request.context.epochs
                || !usable(&candidate.binding)
                || candidate.evidence.is_empty()
                || candidate.evidence.len() > 64
                || !(gate)(candidate, request)
                || !candidate
                    .evidence
                    .iter()
                    .all(|r| self.source_live(r, &request.context.use_scope))
                || evidence_of(&candidate.binding).is_none_or(|r| !candidate.evidence.contains(r))
            {
                continue;
            }
            let explicit = matches!(request.kind,DeixisKind::Explicit {object} if matches!(&candidate.binding,ObjectBinding::Bound {object_id,..} if *object_id==object))
                && candidate.tier == CandidateTier::Explicit;
            let recent = matches!(request.kind, DeixisKind::Recent)
                && candidate.tier == CandidateTier::RecentThread
                && candidate.seen.boot == now.boot
                && candidate.seen.monotonic_ms <= now.monotonic_ms
                && now.monotonic_ms - candidate.seen.monotonic_ms < 300_000
                && candidate.origin == CaptureOrigin::Original;
            if explicit || recent {
                if !result
                    .candidates
                    .iter()
                    .any(|b| binding_key(b) == binding_key(&candidate.binding))
                {
                    result.candidates.push(candidate.binding.clone());
                }
            } else if candidate.tier == CandidateTier::Historical {
                historical.push(candidate.binding.clone());
            }
        }
        if result.selected.is_none()
            && !matches!(request.kind, DeixisKind::Current)
            && result.candidates.len() == 1
        {
            result.selected = result.candidates.first().cloned();
            result.basis = "unique_permitted_reference".into();
        }
        if result.selected.is_none() {
            if result.candidates.is_empty() {
                result.candidates = historical;
            }
            result.clarification = Some(
                if result.requires_refresh {
                    "需要重新读取当前窗口，以确认“这个”指向的对象。"
                } else if result.candidates.len() > 1 {
                    "有多个可能对象，请确认对象名称或所属项目。"
                } else {
                    "请确认所指对象的名称或项目。"
                }
                .into(),
            );
        }
        result.requires_file_binding =
            !matches!(result.selected, Some(ObjectBinding::Bound { .. }));
        if !(self.read_gate)(&request.context) {
            return Err(UnderstandingError::Unavailable);
        }
        if let Some(old) = view {
            let fresh = self
                .read(&request.context)?
                .ok_or(UnderstandingError::Unavailable)?;
            if fresh.snapshot.revision != old.snapshot.revision || fresh.freshness != old.freshness
            {
                return Err(UnderstandingError::Unavailable);
            }
        }
        for binding in result.selected.iter().chain(&result.candidates) {
            if evidence_of(binding).is_none_or(|r| !self.source_live(r, &request.context.use_scope))
            {
                return Err(UnderstandingError::Unavailable);
            }
        }
        for candidate in &request.candidates {
            if result
                .selected
                .iter()
                .chain(&result.candidates)
                .any(|binding| binding_key(binding) == binding_key(&candidate.binding))
                && (!(gate)(candidate, request)
                    || !candidate
                        .evidence
                        .iter()
                        .all(|r| self.source_live(r, &request.context.use_scope)))
            {
                return Err(UnderstandingError::Unavailable);
            }
        }
        Ok(result)
    }
    pub fn serialized_deixis(
        &self,
        request: &DeixisRequest,
        gate: &DeixisGate,
    ) -> Result<Zeroizing<Vec<u8>>, UnderstandingError> {
        let result = self.resolve_deixis(request, gate)?;
        let bytes =
            Zeroizing::new(serde_json::to_vec(&result).map_err(|_| UnderstandingError::Invalid)?);
        let current = self.resolve_deixis(request, gate)?;
        if serde_json::to_value(&current).map_err(|_| UnderstandingError::Invalid)?
            != serde_json::to_value(&result).map_err(|_| UnderstandingError::Invalid)?
        {
            return Err(UnderstandingError::Unavailable);
        }
        Ok(bytes)
    }
}
