#![allow(dead_code)] // Different integration binaries consume different fixtures.
use memoweave_domain::*;
use memoweave_execution::*;
use memoweave_policy::{Channel, DataRoute, Resource, UseScope};
use memoweave_retrieval::*;

pub(crate) fn now() -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339("2026-11-13T02:00:00Z")
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
#[allow(dead_code)] // Shared fixture; each integration binary uses a subset.
pub(crate) fn descriptor() -> BackendDescriptor {
    BackendDescriptor {
        backend_id: CODEX_BACKEND_ID.into(),
        harness_version: "0.167.0".into(),
        protocol_sha256: "a".repeat(64),
        model_provider: "openai".into(),
        model: "installed-probe-model".into(),
        data_route: DataRoute::External {
            provider_id: "openai".into(),
        },
        capabilities: BackendCapabilities {
            structured_drafts: true,
            ephemeral_threads: true,
            interruption: true,
            native_tools: false,
            original_file_edits: false,
            external_delivery: false,
            provider_hard_output_token_limit: false,
        },
    }
}
pub(crate) fn request() -> ExecutionRequest {
    let at = now();
    let mut expires = at.clone();
    expires.utc += chrono::Duration::seconds(30);
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    ExecutionRequest {
        schema_version: 1,
        run: RunId::new(),
        backend_id: CODEX_BACKEND_ID.into(),
        context: ContextPackage {
            temporal_basis: None,
            work_events: vec![],
            schema_version: 1,
            package_id: RunId::new(),
            query_id: RunId::new(),
            query_revision: 1,
            mode: QueryMode::Current,
            goal: "准备灯塔预算核对草稿".into(),
            project: None,
            facts: vec![],
            evidence: vec![],
            gaps: vec![],
            conflicts: vec![],
            token_measure: TokenMeasure::ConservativeByteBound {
                maximum_tokens: 2048,
            },
            created_at: at,
            expires_at: expires.clone(),
            epochs: epochs.clone(),
            memory_seq: 7,
            use_scope: UseScope::LongTerm,
        },
        scope: ExecutionScope {
            grant: GrantId::new(),
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            output_root: Resource {
                channel: Channel::OutputDirectory,
                id: "explicit-output-root".into(),
            },
            formats: vec![OutputFormat::Markdown, OutputFormat::Docx],
            use_scope: UseScope::LongTerm,
            route: DataRoute::External {
                provider_id: "openai".into(),
            },
            expires_at: expires,
            epochs,
        },
        output_stem: "灯塔预算草稿".into(),
        reasoning: None,
        provider: None,
        model: None,
    }
}
