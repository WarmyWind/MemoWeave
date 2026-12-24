//! Contribution describes the supported part of an action, never all team work.
use crate::*;
use memoweave_domain::EntityId;
use memoweave_ingestion::EvidenceRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Participation {
    Unknown,
    ViewingOthers,
    LocalEdit,
    DraftCreation,
    DataReview,
    Coordination,
    TeamResult,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CreationOrigin {
    Human,
    Agent,
    Mixed,
    Other,
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContributionRecord {
    pub kind: Contribution,
    pub actor: Option<EntityId>,
    pub participation: Participation,
    pub extent: String,
    pub evidence: Vec<EvidenceRef>,
    pub claims_whole_team_result_as_personal: bool,
}
/// `participation`, `creator` and actor identity come from the Core authority
/// port, independently of a model's contribution/identity labels.
pub fn bounded_contribution(
    actor: Option<EntityId>,
    owner: EntityId,
    participation: Participation,
    creator: CreationOrigin,
    extent: &str,
    evidence: Vec<EvidenceRef>,
) -> Result<ContributionRecord, UnderstandingError> {
    if extent.trim().is_empty() || extent.len() > 2048 || evidence.is_empty() || evidence.len() > 64
    {
        return Err(UnderstandingError::Invalid);
    }
    let kind = if participation == Participation::TeamResult {
        Contribution::TeamOutcome
    } else if matches!(creator, CreationOrigin::Agent | CreationOrigin::Mixed) {
        Contribution::AgentAssisted
    } else if actor != Some(owner) {
        Contribution::Unknown
    } else {
        match participation {
            Participation::ViewingOthers => Contribution::ReviewedOthers,
            Participation::DataReview | Participation::Coordination => Contribution::Collaborative,
            Participation::LocalEdit | Participation::DraftCreation
                if creator == CreationOrigin::Human =>
            {
                Contribution::SelfAuthored
            }
            _ => Contribution::Unknown,
        }
    };
    Ok(ContributionRecord {
        kind,
        actor: if participation == Participation::TeamResult {
            None
        } else {
            actor
        },
        participation,
        extent: extent.into(),
        evidence,
        claims_whole_team_result_as_personal: false,
    })
}
