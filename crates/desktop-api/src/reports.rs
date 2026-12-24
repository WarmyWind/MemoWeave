use memoweave_domain::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    VerifiedFromBasis,
    NeedsRecheck,
    SourceWithdrawn,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportExportFormat {
    Markdown,
    Docx,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportRow {
    pub id: EntityId,
    pub title: String,
    pub period: Option<TimeRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub revision: u64,
    pub status: ReportStatus,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportCoverageView {
    pub period: TimeRange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub timezone: String,
    pub knowledge_as_of: TimeMark,
    pub business_as_of: TimeMark,
    pub candidate_count: u64,
    pub unknown_occurrence_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReportBodyBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph {
        text: String,
        sources: Vec<String>,
    },
    List {
        items: Vec<String>,
        sources: Vec<String>,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
        sources: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportEvidenceView {
    pub id: String,
    pub label: String,
    pub quote: Option<String>,
    pub event: Option<EntityId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportReaderView {
    pub body: RevisionRef,
    pub title: String,
    pub status: ReportStatus,
    pub edited: bool,
    pub newer_basis: Option<RevisionRef>,
    pub coverage: Option<ReportCoverageView>,
    pub blocks: Vec<ReportBodyBlock>,
    pub sources: Vec<ReportEvidenceView>,
    pub markdown_revision: Option<u64>,
    pub docx_revision: Option<u64>,
    pub policy_revision: u64,
}
