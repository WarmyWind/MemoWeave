use crate::DetailPerson;
use memoweave_domain::{EntityId, RevisionRef};
use memoweave_memory_graph::{NodeKind, Relation};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceSettingsTarget {
    Model,
    Memory,
    Microphone,
    Screen,
    Phone,
    Owner,
    Capture,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceRoute {
    Unhandled,
    Settings {
        target: WorkspaceSettingsTarget,
    },
    AudioCaptureSettings,
    ReportScope {
        start: Option<String>,
        end: Option<String>,
        project_query: String,
        projects: Vec<DetailPerson>,
        all_projects: bool,
        expected_policy: u64,
        skill: String,
    },
    SpeakerReview {
        name: String,
        episodes: Vec<SpeakerReviewTarget>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeakerReviewTarget {
    pub episode: EntityId,
    pub label: String,
    pub version: String,
    pub segment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonDirectoryEntry {
    pub node: String,
    pub person: Option<EntityId>,
    pub name: String,
    pub addresses: Vec<String>,
    pub identity: Option<String>,
    pub project_role: Option<String>,
    pub evidence: Option<String>,
    pub voice: String,
    pub voice_revision: Option<RevisionRef>,
    pub links: Vec<PersonRelationship>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonRelationship {
    pub node: String,
    pub kind: NodeKind,
    pub label: String,
    pub relation: Relation,
    pub status: String,
}
