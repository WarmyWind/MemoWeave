use super::*;
use crate::profile::LocalProfile;
use chrono::TimeZone;
use memoweave_domain::*;
use memoweave_ingestion::{
    Availability, DocumentUnit, EvidenceLocator, EvidenceRef, ImportPurpose, ParsedUnit,
    ProcessingState, RepresentationView, SourceAvailability, SourceLifecycle, UnavailableReason,
};
use memoweave_policy::{Channel, Grant, Permission, Resource};
use memoweave_retrieval::{FulltextIndex, fulltext::IndexRequest, semantic::SemanticHit};
use sha2::{Digest, Sha256};

fn post_json(addr: SocketAddr, path: &str, token: &str, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n\
         X-MemoWeave-Token: {token}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let code = out.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).unwrap_or(0);
    let raw = out.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("{}");
    (code, serde_json::from_str(raw).unwrap_or_else(|_| json!({"raw": raw})))
}

struct TestEnv {
    _dir: tempfile::TempDir,
    profile: Arc<LocalProfile>,
    sources: Arc<SourceStore>,
    fts: Arc<FulltextIndex>,
    epochs: Epochs,
}

impl TestEnv {
    fn open() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        let snap = profile.policy().snapshot().unwrap();
        let mut grants = snap.grants;
        grants.push(Grant {
            id: GrantId::new(), permission: Permission::Memory,
            resources: [crate::profile::memory_resource()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm, external_providers: Default::default(),
            expires_at: None, revoked: false,
        });
        profile.policy().replace_grants(snap.epochs.policy, grants, "hybrid-bridge-test").unwrap();
        let sources = Arc::new(SourceStore::new(
            profile.storage().module_writer("ING").unwrap(),
            profile.storage().read_view(),
            Arc::new(profile.blobs().unwrap()),
            Arc::new(|_, _| true),
        ));
        let memory = Arc::new(MemoryRepository::new(
            profile.storage().module_writer("MEM").unwrap(),
            profile.storage().read_view(),
            sources.clone(),
            Arc::new(|_| true),
        ).unwrap());
        let fts = Arc::new(FulltextIndex::new(
            profile.storage().module_writer("RET").unwrap(),
            profile.storage().read_view(),
            sources.clone(),
            memory,
            Arc::new(|_| true),
            Arc::new(|_| true),
        ));
        let epochs = profile.policy().cache_stamp().unwrap().epochs;
        Self { _dir: dir, profile, sources, fts, epochs }
    }

    fn seed(&self, name: &str, text: &str, utc: chrono::DateTime<chrono::Utc>) -> (SourceRef, RevisionRef, String) {
        let sr = SourceRef { device_id: self.profile.identity().device, stream_id: StreamId::new(), sequence: 1 };
        let rev = RevisionRef { entity_id: EntityId::new(), revision_id: RevisionId::new(), number: 1 };
        let tm = TimeMark { utc, original_timezone: "Asia/Shanghai".into(), uncertainty_ms: 0 };
        let unavail = Availability::Unavailable { reason: UnavailableReason::Pending };
        let rec = SourceRecord {
            schema_version: 1, source: sr.clone(), revision: rev,
            kind: SourceKind::ImportedDocument,
            resource: Resource { channel: Channel::File, id: format!("doc-{}", sr.stream_id) },
            display_name: name.into(), mime_type: "text/markdown".into(),
            content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
            content_bytes: text.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: tm.clone() },
                captured_at: tm.clone(), received_at: tm.clone(), recorded_at: tm,
                valid: None, monotonic: None,
            },
            provenance: None, purpose: ImportPurpose::Background, use_scope: UseScope::LongTerm,
            availability: SourceAvailability { raw: Availability::Available, excerpt: unavail.clone(), transcript: unavail.clone(), image: unavail },
            processing: ProcessingState::Received, lifecycle: SourceLifecycle::Active,
            epochs: self.epochs.clone(),
        };
        let accepted = self.sources.accept(rec, text.as_bytes()).unwrap();
        let published = self.sources.publish_representation(&sr, &accepted.revision, RepresentationView {
            source: sr.clone(), revision: accepted.revision.clone(),
            units: vec![ParsedUnit { unit: DocumentUnit::Text, text: text.into(), audio_range: None }],
            gaps: vec![], audio_layout: None, image_layout: None, extensions: vec![],
        }, false).unwrap();
        let ev = EvidenceRef {
            source: sr.clone(), source_revision: published.revision.clone(),
            locator: EvidenceLocator::Text { unit: DocumentUnit::Text, start_char: 0, end_char: text.chars().count() as u32 },
        };
        let sid = sr.idempotency_key();
        self.fts.upsert(IndexRequest {
            operation: RunId::new(), document_key: format!("doc:{sid}"), reference: ev,
            project: None, catalog_ids: vec![], use_scope: UseScope::LongTerm,
            processing_epochs: self.epochs.clone(),
        }).unwrap();
        (sr, published.revision, sid)
    }
}

#[test]
fn search_memory_fts5_scales_beyond_300_sources_without_truncation() {
    let env = TestEnv::open();
    let now = chrono::Utc::now();
    let mut target_sid = String::new();
    for i in 0..320 {
        let name = format!("batch-doc-{i:03}.md");
        let text = if i == 315 {
            "第315号麒麟架构容灾演练结论：冷备切换耗时压降至42秒，验收通过。".to_owned()
        } else {
            format!("普通日常周报编号{i}，常规研发进度同步与例行巡检记录。")
        };
        let (_, _, sid) = env.seed(&name, &text, now - chrono::Duration::hours(320 - i));
        if i == 315 {
            target_sid = sid;
        }
    }
    let handle = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
        sources: env.sources.clone(), memory: None, kb: None,
        fulltext: Some(env.fts.clone()), semantic: None, semantic_search: None,
        processing_epochs: Some(env.epochs.clone()),
        retrieval_scope: UseScope::LongTerm,
        permit_source: Arc::new(|_| true), allowed_source_ids: None, max_calls: 8,
        allow_visual_chat_context: false, perception: None, turn_visuals: None,
        app_control_root: None, allow_high_risk: false,
    }).unwrap();
    let (code, val) = post_json(handle.addr, "/v1/search_memory", &handle.spec().token, r#"{"query":"麒麟架构冷备切换"}"#);
    assert_eq!(code, 200);
    let items = val["items"].as_array().unwrap();
    assert!(!items.is_empty(), "expected source #315 hit: {val}");
    assert_eq!(items[0]["source_id"], target_sid);
    let (c2, slice) = post_json(handle.addr, "/v1/get_source_slice", &handle.spec().token, &json!({"source_id": target_sid}).to_string());
    assert_eq!(c2, 200);
    assert!(slice["text"].as_str().unwrap().contains("42秒"));
}

#[test]
fn search_memory_recency_breaks_tie_and_semantic_paraphrase_surfaces_via_rrf() {
    let env = TestEnv::open();
    let dt_old = chrono::Utc.with_ymd_and_hms(2026, 10, 5, 10, 0, 0).unwrap();
    let dt_new = chrono::Utc.with_ymd_and_hms(2026, 11, 18, 10, 0, 0).unwrap();
    let (_, _, old_id) = env.seed("星河方案-10月.md", "星河方案发布预算核定与上线窗口说明。", dt_old);
    let (_, _, new_id) = env.seed("星河方案-11月.md", "星河方案发布预算核定与上线窗口说明。", dt_new);
    let (sem_sr, sem_rev, sem_id) = env.seed(
        "财务拨款备忘.md",
        "年度研发资金池调拨与成本控制明细。",
        dt_old,
    );
    let sem_ref = EvidenceRef {
        source: sem_sr,
        source_revision: sem_rev,
        locator: EvidenceLocator::Text { unit: DocumentUnit::Text, start_char: 0, end_char: 18 },
    };
    let sem_fn: BridgeSemanticSearchFn = Arc::new(move |q: &str, _| {
        if q.contains("经费") {
            vec![SemanticHit {
                document_key: "sem-paraphrase".into(),
                reference: sem_ref.clone(),
                project: None,
                exact_text: "年度研发资金池调拨与成本控制明细。".into(),
                score: 0.89,
            }]
        } else {
            vec![]
        }
    });
    let handle = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
        sources: env.sources.clone(), memory: None, kb: None,
        fulltext: Some(env.fts.clone()), semantic: None, semantic_search: Some(sem_fn),
        processing_epochs: Some(env.epochs.clone()),
        retrieval_scope: UseScope::LongTerm,
        permit_source: Arc::new(|_| true), allowed_source_ids: None, max_calls: 8,
        allow_visual_chat_context: false, perception: None, turn_visuals: None,
        app_control_root: None, allow_high_risk: false,
    }).unwrap();
    let tok = handle.spec().token;
    let (c1, v1) = post_json(handle.addr, "/v1/search_memory", &tok, r#"{"query":"星河方案发布预算"}"#);
    assert_eq!(c1, 200);
    let items1 = v1["items"].as_array().unwrap();
    assert!(items1.len() >= 2, "{v1}");
    assert_eq!(items1[0]["source_id"], new_id, "newer 2026-11-18 doc should rank above 2026-10-05: {v1}");
    assert_eq!(items1[1]["source_id"], old_id);
    let (c2, v2) = post_json(handle.addr, "/v1/search_memory", &tok, r#"{"query":"研发经费划转"}"#);
    assert_eq!(c2, 200);
    let items2 = v2["items"].as_array().unwrap();
    assert!(items2.iter().any(|i| i["source_id"] == sem_id), "semantic paraphrase hit missing: {v2}");
}
