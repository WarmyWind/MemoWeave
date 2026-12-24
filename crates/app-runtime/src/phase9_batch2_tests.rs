//! Comprehensive zero-API unit tests for Phase IX Batch 2 Backend (Tracks 23A, 23B, 23C, 24A, 24B).
use crate::{
    desktop_root::DesktopRoot,
    kb_retrieval_bridge::{RetrievalBridgeConfig, RetrievalBridgeHandle},
    visual_context::{TurnVisualsDir, detect_image_mime_and_ext},
};
use chrono::{TimeZone, Utc};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::{
    Availability, DocumentUnit, ImportPurpose, ParsedUnit, ProcessingState, RepresentationView,
    SourceAvailability, SourceLifecycle, SourceRecord, UnavailableReason,
};
use memoweave_policy::{Channel, Grant, Permission, Resource, UseScope};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    sync::{Arc, Mutex},
    time::Duration,
};

const TINY_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde\x00\x00\x00\x0cIDATx\x9cc\xf8\xcf\xc0\x00\x00\x03\x01\x01\x00\x18\xdd\x8d\xb0\x00\x00\x00\x00IEND\xaeB`\x82";
const TINY_JPEG: &[u8] = b"\xFF\xD8\xFF\xE0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xFF\xD9";
const TINY_WEBP: &[u8] = b"RIFF\x14\x00\x00\x00WEBPVP8 \x08\x00\x00\x00\x00\x00\x00\x00";

fn valid_tiny_png() -> Vec<u8> {
    let rgba = vec![55u8; 4 * 4 * 4];
    memoweave_capture_screen_windows::visual_utils::invert_region_png(
        &rgba,
        4,
        memoweave_capture_screen_windows::PixelRect {
            left: 0,
            top: 0,
            width: 4,
            height: 4,
        },
    )
    .unwrap()
}

fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
    .unwrap()
}

fn open_root() -> (tempfile::TempDir, Arc<DesktopRoot>) {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } = ask(&root, DesktopAction::GetMemorySettings {}) else {
        panic!("expected MemorySettings");
    };
    let _ = ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    );
    (dir, root)
}

fn http_post(addr: SocketAddr, path: &str, token: &str, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nX-MemoWeave-Token: {token}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let code = out
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let raw = out.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("{}");
    (code, serde_json::from_str(raw).unwrap_or_else(|_| json!({"raw": raw})))
}

#[test]
fn track23a_visual_chat_context_opt_in_default_off_cap_bridge_and_raii_drop() {
    let (dir, root) = open_root();
    // 1. Default policy has allow_visual_chat_context == false & magic-byte validation works
    let DesktopView::PerceptionPolicy { policy } = ask(&root, DesktopAction::GetPerceptionPolicy {}) else { panic!() };
    assert!(!policy.allow_visual_chat_context);
    assert_eq!(detect_image_mime_and_ext(TINY_PNG), Some(("image/png", "png")));
    assert_eq!(detect_image_mime_and_ext(TINY_JPEG), Some(("image/jpeg", "jpg")));
    assert_eq!(detect_image_mime_and_ext(TINY_WEBP), Some(("image/webp", "webp")));
    assert_eq!(detect_image_mime_and_ext(b"not-an-image"), None);
    let oversized = vec![0x89u8; crate::visual_context::MAX_VISUAL_IMAGE_BYTES + 1];
    assert_eq!(detect_image_mime_and_ext(&oversized), None);

    // Toggle opt-in true and verify persistence via SavePerceptionPolicy / GetPerceptionPolicy
    let mut updated_pol = policy.clone();
    updated_pol.allow_visual_chat_context = true;
    let DesktopView::PerceptionPolicy { policy: saved_pol } = ask(
        &root,
        DesktopAction::SavePerceptionPolicy {
            expected_revision: Some(policy.revision),
            policy: updated_pol,
        },
    ) else { panic!() };
    assert!(saved_pol.allow_visual_chat_context);

    // Seed 4 authorized visual sources (PNG, JPEG, WebP, PNG) + 1 unauthorized visual source
    let profile = root.profile().clone();
    let sources = Arc::new(memoweave_ingestion::SourceStore::new(
        profile.storage().module_writer("ING").unwrap(),
        profile.storage().read_view(),
        Arc::new(profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    ));
    let epochs = profile.policy().cache_stamp().unwrap().epochs;
    let snap = profile.policy().snapshot().unwrap();
    let mut grants = snap.grants;
    let ok_res = Resource { channel: Channel::ImportedImage, id: "ok-img".into() };
    let deny_res = Resource { channel: Channel::ImportedImage, id: "secret-img".into() };
    for r in [&ok_res, &deny_res] {
        grants.push(Grant {
            id: GrantId::new(), permission: Permission::Memory,
            resources: [r.clone()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm, external_providers: Default::default(),
            expires_at: None, revoked: false,
        });
    }
    profile.policy().replace_grants(snap.epochs.policy, grants, "vis-test").unwrap();
    let now = TimeMark { utc: Utc::now(), original_timezone: "Asia/Shanghai".into(), uncertainty_ms: 0 };
    let unavail = Availability::Unavailable { reason: UnavailableReason::Pending };
    let seed_img = |res: Resource, name: &str, mime: &str, bytes: &[u8], ocr: &str| {
        let sr = SourceRef { device_id: profile.identity().device, stream_id: StreamId::new(), sequence: 1 };
        let rev = RevisionRef { entity_id: EntityId::new(), revision_id: RevisionId::new(), number: 1 };
        let rec = SourceRecord {
            schema_version: 1, source: sr.clone(), revision: rev,
            kind: SourceKind::ImportedImage, resource: res, display_name: name.into(),
            mime_type: mime.into(), content_sha256: format!("{:x}", Sha256::digest(bytes)),
            content_bytes: bytes.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: now.clone() },
                captured_at: now.clone(), received_at: now.clone(), recorded_at: now.clone(),
                valid: None, monotonic: None,
            },
            provenance: None, purpose: ImportPurpose::Background, use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: Availability::Available, excerpt: unavail.clone(),
                transcript: unavail.clone(), image: Availability::Available,
            },
            processing: ProcessingState::Received, lifecycle: SourceLifecycle::Active,
            epochs: epochs.clone(),
        };
        let acc = sources.accept(rec, bytes).unwrap();
        sources.publish_representation(&sr, &acc.revision, RepresentationView {
            source: sr.clone(), revision: acc.revision.clone(),
            units: vec![ParsedUnit { unit: DocumentUnit::Text, text: ocr.into(), audio_range: None }],
            gaps: vec![], audio_layout: None, image_layout: None, extensions: vec![],
        }, false).unwrap();
    };
    seed_img(ok_res.clone(), "架构图1.png", "image/png", TINY_PNG, "星桥架构拓扑图");
    seed_img(ok_res.clone(), "架构图2.jpg", "image/jpeg", TINY_JPEG, "星桥冷备架构");
    seed_img(ok_res.clone(), "架构图3.webp", "image/webp", TINY_WEBP, "星桥流量监控架构");
    seed_img(ok_res.clone(), "架构图4.png", "image/png", TINY_PNG, "星桥第四张架构图");
    seed_img(deny_res, "机密薪酬图.png", "image/png", TINY_PNG, "星桥绝密薪酬");

    // 2. Bridge with allow_visual_chat_context == false -> returns enabled:false, items:[], ZERO temp files!
    let run_off = RunId::new();
    let tv_off = Arc::new(Mutex::new(TurnVisualsDir::new(dir.path(), run_off)));
    let h_off = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
        sources: sources.clone(), memory: None, kb: None, fulltext: None, semantic: None,
        semantic_search: None, processing_epochs: None, retrieval_scope: UseScope::LongTerm,
        permit_source: Arc::new(|r| r.resource.id != "secret-img"), allowed_source_ids: None,
        max_calls: 8, allow_visual_chat_context: false, perception: None, turn_visuals: Some(tv_off.clone()),
        app_control_root: None, allow_high_risk: false,
    }).unwrap();
    let (c_off, v_off) = http_post(h_off.spec().url.strip_prefix("http://").unwrap().parse().unwrap(), "/v1/list_visual_sources", &h_off.spec().token, r#"{"query":"星桥"}"#);
    assert_eq!(c_off, 200);
    assert_eq!(v_off["enabled"], false);
    assert_eq!(v_off["items"].as_array().unwrap().len(), 0);
    assert!(!dir.path().join(".turn-visuals").exists(), "default OFF must create ZERO temp dirs/files");
    drop(h_off);
    drop(tv_off);

    // 3. Bridge with allow_visual_chat_context == true -> materializes <= 3 authorized images, excludes denied, RAII Drop cleans up!
    let run_on = RunId::new();
    let expected_dir = dir.path().join(".turn-visuals").join(run_on.to_string());
    let tv_on = Arc::new(Mutex::new(TurnVisualsDir::new(dir.path(), run_on)));
    let h_on = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
        sources: sources.clone(), memory: None, kb: None, fulltext: None, semantic: None,
        semantic_search: None, processing_epochs: None, retrieval_scope: UseScope::LongTerm,
        permit_source: Arc::new(|r| r.resource.id != "secret-img"), allowed_source_ids: None,
        max_calls: 8, allow_visual_chat_context: true, perception: None, turn_visuals: Some(tv_on.clone()),
        app_control_root: None, allow_high_risk: false,
    }).unwrap();
    let (c_on, v_on) = http_post(h_on.spec().url.strip_prefix("http://").unwrap().parse().unwrap(), "/v1/list_visual_sources", &h_on.spec().token, r#"{"query":"星桥","limit":3}"#);
    assert_eq!(c_on, 200);
    assert_eq!(v_on["enabled"], true);
    let items = v_on["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "must cap materialized images at <= 3: {v_on}");
    assert!(!v_on.to_string().contains("机密薪酬"));
    for it in items {
        let p = std::path::Path::new(it["path"].as_str().unwrap());
        assert!(p.is_file(), "materialized visual must exist while turn is active: {}", p.display());
    }
    assert!(expected_dir.is_dir());
    drop(h_on);
    drop(tv_on);
    assert!(!expected_dir.exists(), "RAII Drop must delete .turn-visuals/<run_id>/ completely");
}

#[test]
fn track23b_user_memory_profile_persistence_toggle_off_and_bounded_injection() {
    let (_dir, root) = open_root();
    let DesktopView::UserMemoryProfile { profile: p0 } =
        ask(&root, DesktopAction::GetUserMemoryProfile {}) else { panic!() };
    assert!(p0.enabled);
    assert!(crate::user_memory_profile::format_user_profile_prompt_block(&p0).is_none());

    // Save rich profile exceeding 1,200 chars total -> prompt block MUST be <= 1,200 chars!
    let long_pref = "保持结论先行，列出所有风险与数字依据。".repeat(120);
    let DesktopView::UserMemoryProfile { profile: p1 } = ask(
        &root,
        DesktopAction::SaveUserMemoryProfile {
            enabled: true,
            display_role: "首席架构师 / 基础设施负责人".into(),
            reporting_style: "结论先行，分点列出风险、负责人与截止日期".into(),
            focus_projects: vec!["星桥迁移".into(), "玄武冷备".into(), "星桥迁移".into()],
            domain_glossary: vec!["RPO: 恢复点目标".into(), "SLA: 服务等级协议".into()],
            custom_preferences: long_pref,
        },
    ) else { panic!() };
    assert!(p1.enabled);
    assert_eq!(p1.focus_projects, vec!["星桥迁移", "玄武冷备"]);
    assert!(p1.updated_at_ms > 0);
    let block = root.kb_store_for_test().active_user_profile_prompt_block().unwrap();
    assert!(block.contains("首席架构师"));
    assert!(block.contains("星桥迁移"));
    assert!(
        block.chars().count() <= crate::user_memory_profile::MAX_USER_PROFILE_PROMPT_CHARS,
        "prompt block exceeded 1200 chars: {}",
        block.chars().count()
    );

    // Toggle OFF -> MUST omit injection completely!
    let DesktopView::UserMemoryProfile { profile: p2 } = ask(
        &root,
        DesktopAction::SaveUserMemoryProfile {
            enabled: false,
            display_role: p1.display_role.clone(),
            reporting_style: p1.reporting_style.clone(),
            focus_projects: p1.focus_projects.clone(),
            domain_glossary: p1.domain_glossary.clone(),
            custom_preferences: "精简回复".into(),
        },
    ) else { panic!() };
    assert!(!p2.enabled);
    assert!(root.kb_store_for_test().active_user_profile_prompt_block().is_none());
}

#[test]
fn track23c_work_briefings_daily_weekly_idempotent_refine_fallback_and_dismiss() {
    let (_dir, root) = open_root();
    // Save & read briefing settings
    let DesktopView::BriefingSettings { settings: s } = ask(
        &root,
        DesktopAction::SaveBriefingSettings {
            daily_enabled: true,
            daily_hm: "18:30".into(),
            weekly_enabled: true,
            weekly_weekday: 1,
            weekly_hm: "09:00".into(),
        },
    ) else { panic!() };
    assert!(s.daily_enabled && s.weekly_enabled && s.weekly_weekday == 1);
    let DesktopView::BriefingSettings { settings: s2 } =
        ask(&root, DesktopAction::GetBriefingSettings {}) else { panic!() };
    assert_eq!(s2.daily_hm, "18:30");

    // Seed realistic work progress, open todo, conflict (via grooming), and upcoming deadline!
    let anchor = Utc.with_ymd_and_hms(2026, 12, 20, 10, 0, 0).unwrap();
    let _ = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "project".into(), title: "星桥集群割接".into(),
            summary: "原预算120万，计划 2026-12-28 完成生产割接验收。".into(),
            tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    });
    let _ = ask(&root, DesktopAction::KbCreateTimelineEntry {
        input: KbCreateTimelineEntryInput {
            entry_type: "decision".into(), title: "星桥预算评审会".into(),
            body: "星桥集群割接预算调整为180万元，并确认 2026-12-25 完成演练。".into(),
            occurred_date: "2026-12-20".into(), occurred_time: "14:00".into(),
            tags: vec![], project_id: None, person_ids: vec![], todo_status: None,
        },
    });
    let _ = ask(&root, DesktopAction::KbCreateTimelineEntry {
        input: KbCreateTimelineEntryInput {
            entry_type: "todo".into(), title: "核对冷备切换脚本".into(),
            body: "需在 2026-12-24 前完成回归验证。".into(),
            occurred_date: "2026-12-20".into(), occurred_time: "15:00".into(),
            tags: vec![], project_id: None, person_ids: vec![], todo_status: Some("open".into()),
        },
    });
    let _ = ask(&root, DesktopAction::RunKbGrooming { deep: false, force: true });

    // Generate daily briefing (0-API)
    let (daily1, created1) = root.generate_work_briefing_at("daily", anchor).unwrap();
    assert!(created1);
    assert_eq!(daily1.period_label, "2026-12-20");
    assert!(!daily1.progress_items.is_empty(), "expected progress: {daily1:?}");
    assert!(!daily1.open_todos.is_empty(), "expected open todos: {daily1:?}");
    assert!(!daily1.conflicts.is_empty(), "expected grooming conflicts: {daily1:?}");
    assert!(daily1.deadlines.iter().any(|d| d.contains("2026-12-28") || d.contains("2026-12-25")));
    assert!(!daily1.refined_by_ai);

    // Second generation for same period is strictly idempotent (created == false, same id)!
    let (daily2, created2) = root.generate_work_briefing_at("daily", anchor).unwrap();
    assert!(!created2);
    assert_eq!(daily2.id, daily1.id);

    // Weekly briefing
    let (weekly, w_created) = root.generate_work_briefing_at("weekly", anchor).unwrap();
    assert!(w_created);
    assert!(weekly.period_label.starts_with("2026-W"));
    assert!(!weekly.progress_items.is_empty());

    // Refine unconfigured -> graceful fallback used_ai == false
    let DesktopView::WorkBriefingRefined { used_ai, .. } =
        ask(&root, DesktopAction::RefineWorkBriefing { id: daily1.id.clone() }) else { panic!() };
    assert!(!used_ai);

    // Refine with mock invoker -> used_ai == true & persisted!
    let mock_inv = |_: &str| -> Result<String, String> {
        Ok(r##"{"title":"精炼工作日报","summary_md":"# 精炼工作日报\n- 核心进展已汇总"}"##.into())
    };
    let DesktopView::WorkBriefingRefined { briefing: ref_b, used_ai: u2, .. } =
        root.refine_work_briefing_with_invoker(&daily1.id, Some(&mock_inv)).unwrap() else { panic!() };
    assert!(u2 && ref_b.refined_by_ai && ref_b.title == "精炼工作日报");

    // Dismiss daily -> hidden from default list, visible with include_dismissed=true
    let DesktopView::WorkBriefingDismissed { pending_count, .. } =
        ask(&root, DesktopAction::DismissWorkBriefing { id: daily1.id.clone() }) else { panic!() };
    assert_eq!(pending_count, 1);
    let DesktopView::WorkBriefings { briefings: active } =
        ask(&root, DesktopAction::ListWorkBriefings { include_dismissed: Some(false) }) else { panic!() };
    assert_eq!(active.len(), 1);
    let DesktopView::WorkBriefings { briefings: all } =
        ask(&root, DesktopAction::ListWorkBriefings { include_dismissed: Some(true) }) else { panic!() };
    assert_eq!(all.len(), 2);
}

#[test]
fn track24a_obsidian_markdown_vault_export_edit_add_incremental_import_and_idempotency() {
    let (_dir, root) = open_root();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault_str = vault_dir.path().to_string_lossy().into_owned();

    let DesktopView::KbNodeSaved { node: n1 } = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "project".into(), title: "星桥迁移方案".into(),
            summary: "停机窗口 15 分钟，核心数据库双活迁移。".into(),
            tags: vec!["核心项目".into()], aliases: vec!["星桥".into()],
            project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    }) else { panic!() };
    let DesktopView::KbNodeSaved { node: n2 } = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "topic".into(), title: "玄武冷备集群".into(),
            summary: "异地冷备灾备体系。".into(),
            tags: vec!["容灾".into()], aliases: vec![],
            project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    }) else { panic!() };
    let _ = ask(&root, DesktopAction::KbCreateEdge {
        input: KbCreateEdgeInput {
            source_id: n1.id.clone(), target_id: n2.id.clone(),
            relation: Some("depends_on".into()), relation_label: "依赖".into(), note: None,
        },
    });

    // 1. Export full vault
    let DesktopView::KbVaultExported { exported_nodes, exported_edges, written_files, skipped_unchanged, .. } =
        ask(&root, DesktopAction::ExportKbMarkdownVault { output_dir: vault_str.clone(), include_archived: Some(false) }) else { panic!() };
    assert_eq!(exported_nodes, 2);
    assert_eq!(exported_edges, 1);
    assert_eq!(written_files, 3); // 2 node .md + README.md
    assert_eq!(skipped_unchanged, 0);
    let n1_file = vault_dir.path().join("nodes").join("星桥迁移方案.md");
    let raw_n1 = std::fs::read_to_string(&n1_file).unwrap();
    assert!(raw_n1.contains("title: \"星桥迁移方案\""));
    assert!(raw_n1.contains("- 依赖 [[玄武冷备集群]]"));
    assert!(vault_dir.path().join("README.md").is_file());

    // 2. Re-export immediately -> 0 writes, 3 skipped_unchanged!
    let DesktopView::KbVaultExported { written_files: w2, skipped_unchanged: s2, .. } =
        ask(&root, DesktopAction::ExportKbMarkdownVault { output_dir: vault_str.clone(), include_archived: Some(false) }) else { panic!() };
    assert_eq!(w2, 0);
    assert_eq!(s2, 3);

    // 3. Edit 1 exported file + add 1 new .md file with [[Wikilink]]
    let edited_n1 = raw_n1.replace("停机窗口 15 分钟", "停机窗口压缩至 8 分钟");
    std::fs::write(&n1_file, edited_n1).unwrap();
    let new_file = vault_dir.path().join("nodes").join("青龙压测报告.md");
    std::fs::write(
        &new_file,
        "---\ntitle: \"青龙压测报告\"\nkind: \"decision\"\ntags:\n  - \"压测\"\n---\n\n# 青龙压测报告\n\n压测峰值达 12 万 QPS。\n\n## 关联关系\n\n- 验证 [[星桥迁移方案]]\n",
    ).unwrap();

    // 4. Incremental import -> 1 updated, 1 created, 1 new wikilink edge, 1 skipped unchanged!
    let DesktopView::KbVaultImported { scanned_files, created_nodes, updated_nodes, created_edges, skipped_unchanged: imp_skip, .. } =
        ask(&root, DesktopAction::ImportKbMarkdownVault { input_dir: vault_str.clone() }) else { panic!() };
    assert_eq!(scanned_files, 3);
    assert_eq!(created_nodes, 1);
    assert_eq!(updated_nodes, 1);
    assert_eq!(created_edges, 1);
    assert_eq!(imp_skip, 1);

    let DesktopView::KbGraph { snapshot: g_after } =
        ask(&root, DesktopAction::KbListGraph { query: KbGraphQuery::default() }) else { panic!() };
    let n1_now = g_after.nodes.iter().find(|n| n.id == n1.id).unwrap();
    assert!(n1_now.summary.contains("8 分钟"));
    let n3_now = g_after.nodes.iter().find(|n| n.label == "青龙压测报告").unwrap();
    assert!(g_after.edges.iter().any(|e| e.from == n3_now.id && e.to == n1.id && e.relation_label == "验证"));

    // 5. Second identical import -> 0 changes!
    let DesktopView::KbVaultImported { created_nodes: c2, updated_nodes: u2, created_edges: e2, skipped_unchanged: sk2, .. } =
        ask(&root, DesktopAction::ImportKbMarkdownVault { input_dir: vault_str }) else { panic!() };
    assert_eq!((c2, u2, e2, sk2), (0, 0, 0, 3));
}

#[test]
fn track24b_graph_undo_redo_covers_crud_edges_archive_and_entity_merge_recovery() {
    let (_dir, root) = open_root();
    let list_all = || {
        let DesktopView::KbGraph { snapshot } = ask(&root, DesktopAction::KbListGraph {
            query: KbGraphQuery { archive_mode: KbArchiveMode::All, include_unverified: Some(true), ..Default::default() },
        }) else { panic!() };
        snapshot
    };
    let undo_state = || {
        let DesktopView::KbUndoState { state } = ask(&root, DesktopAction::GetKbUndoState {}) else { panic!() };
        state
    };
    assert!(!undo_state().can_undo && !undo_state().can_redo);

    // 1. Create node + undo + redo
    let DesktopView::KbNodeSaved { node: p1 } = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "person".into(), title: "林知微".into(), summary: "主架构师".into(),
            tags: vec![], aliases: vec![], project_id: None, role: Some("架构师".into()), identity: None, evidence_ids: vec![],
        },
    }) else { panic!() };
    assert!(list_all().nodes.iter().any(|n| n.id == p1.id));
    let DesktopView::KbUndoApplied { direction, state, .. } = ask(&root, DesktopAction::UndoKbAction {}) else { panic!() };
    assert_eq!(direction, "undo");
    assert!(state.can_redo);
    assert!(!list_all().nodes.iter().any(|n| n.id == p1.id));
    let DesktopView::KbUndoApplied { direction: d2, .. } = ask(&root, DesktopAction::RedoKbAction {}) else { panic!() };
    assert_eq!(d2, "redo");
    assert!(list_all().nodes.iter().any(|n| n.id == p1.id));

    // 2. Edit node + undo + redo
    let _ = ask(&root, DesktopAction::KbUpdateNode {
        input: KbUpdateNodeInput {
            node_id: p1.id.clone(), kind: None, title: Some("林知微（更新）".into()),
            summary: Some("更新摘要".into()), tags: None, aliases: None,
            project_id: None, role: None, identity: None, verified: None,
        },
    });
    assert_eq!(list_all().nodes.iter().find(|n| n.id == p1.id).unwrap().label, "林知微（更新）");
    let _ = ask(&root, DesktopAction::UndoKbAction {});
    assert_eq!(list_all().nodes.iter().find(|n| n.id == p1.id).unwrap().label, "林知微");
    let _ = ask(&root, DesktopAction::RedoKbAction {});
    assert_eq!(list_all().nodes.iter().find(|n| n.id == p1.id).unwrap().label, "林知微（更新）");
    let _ = ask(&root, DesktopAction::UndoKbAction {}); // revert back to "林知微" for phonetic dup merge test

    // 3. Create 2nd duplicate person node + project + edge, then delete edge + undo, delete node + undo
    let DesktopView::KbNodeSaved { node: p2 } = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "person".into(), title: "林芝威".into(), summary: "同音错字记录".into(),
            tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    }) else { panic!() };
    let DesktopView::KbNodeSaved { node: proj } = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "project".into(), title: "星桥计划".into(), summary: "核心项目".into(),
            tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    }) else { panic!() };
    let DesktopView::KbEdgeSaved { edge } = ask(&root, DesktopAction::KbCreateEdge {
        input: KbCreateEdgeInput {
            source_id: p2.id.clone(), target_id: proj.id.clone(),
            relation: Some("owner".into()), relation_label: "负责".into(), note: None,
        },
    }) else { panic!() };
    assert!(list_all().edges.iter().any(|e| e.id == edge.id));
    let _ = ask(&root, DesktopAction::KbDeleteEdge { edge_id: edge.id.clone() });
    assert!(!list_all().edges.iter().any(|e| e.id == edge.id));
    let _ = ask(&root, DesktopAction::UndoKbAction {});
    assert!(list_all().edges.iter().any(|e| e.id == edge.id));

    // Delete node (cascading edge) + undo restores BOTH node and edge!
    let _ = ask(&root, DesktopAction::KbDeleteNode { node_id: p2.id.clone() });
    assert!(!list_all().nodes.iter().any(|n| n.id == p2.id));
    let _ = ask(&root, DesktopAction::UndoKbAction {});
    assert!(list_all().nodes.iter().any(|n| n.id == p2.id));
    assert!(list_all().edges.iter().any(|e| e.id == edge.id));

    // 4. Archive & unarchive + undo + redo
    let target = KbArchiveTarget { target_kind: "node".into(), target_id: proj.id.clone() };
    let _ = ask(&root, DesktopAction::KbArchiveItems { targets: vec![target.clone()], archive_bucket: None, archive_reason: None });
    assert!(list_all().nodes.iter().find(|n| n.id == proj.id).unwrap().archived);
    let _ = ask(&root, DesktopAction::UndoKbAction {});
    assert!(!list_all().nodes.iter().find(|n| n.id == proj.id).unwrap().archived);
    let _ = ask(&root, DesktopAction::RedoKbAction {});
    assert!(list_all().nodes.iter().find(|n| n.id == proj.id).unwrap().archived);
    let _ = ask(&root, DesktopAction::KbUnarchiveItems { targets: vec![target] });
    assert!(!list_all().nodes.iter().find(|n| n.id == proj.id).unwrap().archived);

    // 5. Grooming entity_duplicate merge -> undo completely recovers merged node, edge & pending proposal, then redo re-merges!
    let DesktopView::KbGroomRunResult { result: gr } =
        ask(&root, DesktopAction::RunKbGrooming { deep: false, force: true }) else { panic!() };
    let dup = gr.proposals.iter().find(|p| p.kind == "entity_duplicate").expect("expected duplicate proposal").clone();
    let _ = ask(&root, DesktopAction::ResolveKbGroomProposal { proposal_id: dup.id.clone(), action: "merge".into() });
    let after_merge = list_all();
    assert!(!after_merge.nodes.iter().any(|n| n.id == p2.id), "merged node must disappear");
    assert!(after_merge.edges.iter().any(|e| e.from == p1.id && e.to == proj.id), "edge must rewire to p1");

    // UNDO merge -> p2 restored, edge restored back to p2->proj, proposal back to pending!
    let _ = ask(&root, DesktopAction::UndoKbAction {});
    let after_undo_merge = list_all();
    assert!(after_undo_merge.nodes.iter().any(|n| n.id == p2.id), "undo merge MUST recover p2");
    assert!(after_undo_merge.edges.iter().any(|e| e.from == p2.id && e.to == proj.id), "undo merge MUST restore original edge from p2");
    let DesktopView::KbGroomProposals { snapshot: ps } =
        ask(&root, DesktopAction::ListKbGroomProposals { include_resolved: false }) else { panic!() };
    assert!(ps.proposals.iter().any(|p| p.id == dup.id && p.status == "pending"));

    // REDO merge -> p2 merged again, edge rewired to p1 again!
    let _ = ask(&root, DesktopAction::RedoKbAction {});
    let after_redo_merge = list_all();
    assert!(!after_redo_merge.nodes.iter().any(|n| n.id == p2.id));
    assert!(after_redo_merge.edges.iter().any(|e| e.from == p1.id && e.to == proj.id));
}

#[test]
fn track23ab_pi_preamble_respects_profile_toggle_and_visual_optin_with_raii_cleanup() {
    let (dir, root) = open_root();
    let _ = ask(
        &root,
        DesktopAction::SaveUserMemoryProfile {
            enabled: true,
            display_role: "技术VP".into(),
            reporting_style: "极简要点".into(),
            focus_projects: vec!["织记".into()],
            domain_glossary: vec![],
            custom_preferences: "优先展示风险".into(),
        },
    );
    // Seed a screen keyframe via PerceptionStore
    let ev_id = EntityId::new();
    let rel = root.perception_store_for_test().save_keyframe_png(ev_id, &valid_tiny_png()).unwrap();
    root.perception_store_for_test()
        .upsert_event_visual(&crate::perception_policy::EventVisualRecord {
            event_id: ev_id.to_string(),
            keyframe_rel: Some(rel),
            visual_summary: Some("架构监控大盘错误率 0.02%".into()),
            visual_model: Some("test-vlm".into()),
            visual_status: "done".into(),
            window_label: Some("Chrome - 监控面板".into()),
            updated_ms: Utc::now().timestamp_millis(),
        })
        .unwrap();

    // 1. Default allow_visual_chat_context == false -> profile injected, ZERO visuals materialized!
    let run1 = RunId::new();
    let (pre1, guard1) = root.pi_for_test().build_pi_turn_preamble(run1, "监控大盘错误率", true);
    let pre1_str = pre1.expect("user profile must be injected into Pi preamble");
    assert!(pre1_str.contains("技术VP"));
    assert!(!pre1_str.contains("visual_attachments"));
    assert!(guard1.is_none());
    assert!(!dir.path().join(".turn-visuals").exists());

    // 2. Enable allow_visual_chat_context == true -> visual keyframe materialized & hinted; RAII Drop removes dir!
    let DesktopView::PerceptionPolicy { mut policy } = ask(&root, DesktopAction::GetPerceptionPolicy {}) else { panic!() };
    let rev = policy.revision;
    policy.allow_visual_chat_context = true;
    let _ = ask(&root, DesktopAction::SavePerceptionPolicy { expected_revision: Some(rev), policy });

    let run2 = RunId::new();
    let vis_dir = dir.path().join(".turn-visuals").join(run2.to_string());
    let (pre2, guard2) = root.pi_for_test().build_pi_turn_preamble(run2, "监控大盘", true);
    let pre2_str = pre2.unwrap();
    assert!(pre2_str.contains("技术VP"));
    assert!(pre2_str.contains("visual_attachments"));
    assert!(pre2_str.contains("analyze_image"));
    assert!(vis_dir.is_dir());
    drop(guard2);
    assert!(!vis_dir.exists(), "Pi turn RAII guard must clean up .turn-visuals/<run_id>/ on Drop");
}

#[test]
fn track23ab_c1_and_non_text_slice_enforce_default_metadata_only_vs_opt_in_visuals_and_profile() {
    let dir = tempfile::tempdir().unwrap();
    let loc = memoweave_ingestion::EvidenceLocator::Screen {
        left: 0,
        top: 0,
        width: 1280,
        height: 720,
        image_width: 1280,
        image_height: 720,
    };
    // Default OFF: strictly metadata_only_no_audio_or_image_export and no visual keys in C1
    let off_slice = crate::codex_dispatch::format_non_text_slice(&loc, None);
    assert!(off_slice.contains("metadata_only_no_audio_or_image_export"));
    let mut c1_off = json!({"schema_version": 1});
    crate::codex_dispatch::enrich_c1_metadata(&mut c1_off, None, None, false, vec![]);
    assert!(c1_off.get("visual_context_enabled").is_none());
    assert!(c1_off.get("visual_attachments").is_none());
    assert!(c1_off.get("user_profile").is_none());

    // Opt-in ON: visual_attachment_available with real path, C1 visual_context_enabled + user_profile, RAII cleanup on Drop
    let run = RunId::new();
    let mut tv = TurnVisualsDir::new(dir.path(), run);
    let att = tv.materialize_image("src:1", "架构图.png", Some("2026-12-20 10:00".into()), "QPS 12万", &valid_tiny_png()).unwrap();
    let on_slice = crate::codex_dispatch::format_non_text_slice(&loc, Some(&att));
    assert!(on_slice.contains("visual_attachment_available"));
    assert!(!on_slice.contains("metadata_only_no_audio_or_image_export"));
    assert!(std::path::Path::new(&att.path).is_file());
    let mut c1_on = json!({"schema_version": 1});
    crate::codex_dispatch::enrich_c1_metadata(
        &mut c1_on,
        None,
        Some("角色身份：首席架构师".into()),
        true,
        tv.attachments().to_vec(),
    );
    assert_eq!(c1_on["visual_context_enabled"], true);
    assert_eq!(c1_on["visual_attachments"].as_array().unwrap().len(), 1);
    assert_eq!(c1_on["user_profile"], "角色身份：首席架构师");
    let vis_dir = tv.dir_path().to_path_buf();
    drop(tv);
    assert!(!vis_dir.exists());
}

#[test]
fn r38_02_work_briefing_syncs_imported_docs_merges_batches_and_outcomes_with_dedupe_and_range() {
    let (_dir, root) = open_root();
    let profile = root.profile().clone();
    let test_sources = memoweave_ingestion::SourceStore::new(
        profile.storage().module_writer("ING").unwrap(),
        profile.storage().read_view(),
        Arc::new(profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let seed_imported_doc = |display_name: &str, text: &str, imported_at: chrono::DateTime<Utc>| -> SourceRef {
        let sr = SourceRef {
            device_id: profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let snap = profile.policy().snapshot().unwrap();
        let mut grants = snap.grants;
        let res = Resource {
            channel: Channel::File,
            id: format!("root-import-{}", sr.stream_id),
        };
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [res.clone()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
        profile
            .policy()
            .replace_grants(snap.epochs.policy, grants, "r38-02-import")
            .unwrap();
        let epochs = profile.policy().cache_stamp().unwrap().epochs;
        let rev = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        let bytes = text.as_bytes();
        let tm = TimeMark {
            utc: imported_at,
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let unavail = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let rec = SourceRecord {
            schema_version: 1,
            source: sr.clone(),
            revision: rev,
            kind: SourceKind::ImportedDocument,
            resource: res,
            display_name: display_name.into(),
            mime_type: "text/markdown".into(),
            content_sha256: format!("{:x}", Sha256::digest(bytes)),
            content_bytes: bytes.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: tm.clone() },
                captured_at: tm.clone(),
                received_at: tm.clone(),
                recorded_at: tm,
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: Availability::Available,
                excerpt: Availability::Available,
                transcript: unavail.clone(),
                image: unavail,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs.clone(),
        };
        let acc = test_sources.accept(rec, bytes).unwrap();
        profile
            .retention()
            .register_batch(
                vec![memoweave_lifecycle::retention::RetentionRegistration {
                    key: crate::desktop_root::text_retention_key(&sr),
                    owner: "ING".into(),
                    class: memoweave_lifecycle::retention::RetentionClass::WorkText,
                    anchor_ms: Utc::now().timestamp_millis(),
                    explicit_until_ms: None,
                    sources: vec![sr.clone()],
                    derived_keys: vec![],
                }],
                epochs.clone(),
            )
            .unwrap();
        test_sources
            .publish_representation(
                &sr,
                &acc.revision,
                RepresentationView {
                    source: sr.clone(),
                    revision: acc.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: text.into(),
                        audio_range: None,
                    }],
                    gaps: vec![],
                    audio_layout: None,
                    image_layout: None,
                    extensions: vec![],
                },
                false,
            )
            .unwrap();
        let item_id = RunId::new();
        let batch_id = RunId::new();
        let sel = memoweave_ingestion::import_selection::BatchSelection {
            id: batch_id,
            files: vec![memoweave_ingestion::import_selection::BatchFileSelection {
                id: item_id,
                name: display_name.into(),
                bytes: bytes.len() as u64,
                format: "markdown".into(),
                sha256: format!("{:x}", Sha256::digest(bytes)),
                modified_at: Some(TimeMark {
                    utc: imported_at,
                    original_timezone: "Asia/Shanghai".into(),
                    uncertainty_ms: 0,
                }),
                aliases: vec![],
            }],
            candidate_files: 1,
            duplicate_files: 0,
            issues: vec![],
            truncated: false,
            total_bytes: bytes.len() as u64,
            expires_in_seconds: 60,
        };
        let _ = root
            .imports_for_test()
            .batches_store_for_test()
            .begin(
                &sel,
                std::slice::from_ref(&sr),
                ImportPurpose::Background,
                epochs,
                imported_at.timestamp_millis(),
            )
            .unwrap();
        sr
    };

    let dec19 = Utc.with_ymd_and_hms(2026, 12, 19, 6, 0, 0).unwrap();
    let dec05 = Utc.with_ymd_and_hms(2026, 12, 5, 6, 0, 0).unwrap();

    // 1. Business-dated doc imported on 2026-12-19 -> synced as import_doc AND NOT double-counted with import_batch!
    let _ = seed_imported_doc(
        "doc_project_alpha.md",
        "# Alpha 核心架构升级\n日期：2026-12-19\n已完成双活灰度切流，计划 2026-12-28 完成全面验收。\n",
        dec19,
    );
    // 2. Undated doc imported on 2026-12-19 (mirrors 38-V `导入 · doc_updates_nov`) -> appears via live import_batch!
    let _ = seed_imported_doc(
        "doc_updates_nov.md",
        "# 项目十一月进展摘录\n汇总核心联调清单与灰度观测记录。\n",
        dec19,
    );
    // 3. Old doc with old business date & old import timestamp -> MUST be excluded from weekly progress!
    let _ = seed_imported_doc(
        "doc_ancient.md",
        "# 历史归档方案\n日期：2025-10-01\n这是去年的旧文档，不应进入本周工作简报。\n",
        dec05,
    );
    // 4. Voice entry on 2026-12-19 (like `speech_main.wav` in 38-V)
    let _ = ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "voice".into(),
                title: "语音记录 · 请把Q4预算控制在120万元以内".into(),
                body: "负责人林知微周五前确认。".into(),
                occurred_date: "2026-12-19".into(),
                occurred_time: "14:00".into(),
                tags: vec![],
                project_id: None,
                person_ids: vec![],
                todo_status: None,
            },
        },
    );

    // 5. Adopted OutcomeStore work event on 2026-12-19 (in weekly range, outside 2026-12-20 daily range)
    let tm_dec19 = TimeMark {
        utc: dec19,
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    };
    let snap1 = root.profile().policy().snapshot().unwrap();
    let mut grants1 = snap1.grants;
    let out_res = Resource {
        channel: Channel::File,
        id: "r38-outcome-src".into(),
    };
    grants1.push(Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: [out_res.clone()].into_iter().collect(),
        purposes: ["work_memory".into()].into_iter().collect(),
        use_scope: UseScope::LongTerm,
        external_providers: Default::default(),
        expires_at: None,
        revoked: false,
    });
    root.profile()
        .policy()
        .replace_grants(snap1.epochs.policy, grants1, "r38-02-outcome")
        .unwrap();
    let epochs1 = root.profile().policy().cache_stamp().unwrap().epochs;
    let sr = SourceRef {
        device_id: root.profile().identity().device,
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let rev = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    let ev_bytes = b"outcome evidence for project alpha milestone";
    let unavail = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let src_rec = SourceRecord {
        schema_version: 1,
        source: sr.clone(),
        revision: rev,
        kind: SourceKind::ImportedDocument,
        resource: out_res,
        display_name: "outcome_alpha.txt".into(),
        mime_type: "text/plain".into(),
        content_sha256: format!("{:x}", Sha256::digest(ev_bytes)),
        content_bytes: ev_bytes.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Known {
                at: tm_dec19.clone(),
            },
            captured_at: tm_dec19.clone(),
            received_at: tm_dec19.clone(),
            recorded_at: tm_dec19,
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose: ImportPurpose::Background,
        use_scope: UseScope::LongTerm,
        availability: SourceAvailability {
            raw: Availability::Available,
            excerpt: Availability::Available,
            transcript: unavail.clone(),
            image: unavail,
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: epochs1.clone(),
    };
    let acc = test_sources.accept(src_rec, ev_bytes).unwrap();
    profile
        .retention()
        .register_batch(
            vec![memoweave_lifecycle::retention::RetentionRegistration {
                key: crate::desktop_root::text_retention_key(&sr),
                owner: "ING".into(),
                class: memoweave_lifecycle::retention::RetentionClass::WorkText,
                anchor_ms: Utc::now().timestamp_millis(),
                explicit_until_ms: None,
                sources: vec![sr.clone()],
                derived_keys: vec![],
            }],
            epochs1.clone(),
        )
        .unwrap();
    let ev_text = "完成 Alpha 压测闭环并计划 2026-12-27 上线";
    let published = test_sources
        .publish_representation(
            &sr,
            &acc.revision,
            RepresentationView {
                source: sr.clone(),
                revision: acc.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::Text,
                    text: ev_text.into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: vec![],
            },
            false,
        )
        .unwrap();
    let ev_ref = memoweave_ingestion::EvidenceRef {
        source: sr,
        source_revision: published.revision,
        locator: memoweave_ingestion::EvidenceLocator::Text {
            unit: DocumentUnit::Text,
            start_char: 0,
            end_char: ev_text.chars().count() as u32,
        },
    };
    use memoweave_ingestion::EvidenceResolver;
    let _resolved_ok = root
        .modules_for_test()
        .sources
        .resolve(&ev_ref, &UseScope::LongTerm)
        .expect("root sources.resolve must succeed");
    let ep_id = root
        .observation_admission_for_test()
        .ingest_observation(
            &root.modules_for_test().episodes,
            memoweave_understanding::episodes::ObservationInput {
                operation_id: JobId::new(),
                producer_item: "r38-02-outcome-item".into(),
                evidence: ev_ref.clone(),
                origin: memoweave_understanding::ObservationOrigin::ImportedMaterial,
                lane: "test".into(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs1.clone(),
            },
            Arc::new(|| true),
        )
        .unwrap();
    let action_id = RunId::new();
    root.proof_for_test()
        .register_reported(action_id, None, "Alpha 压测闭环里程碑".into());
    root.modules_for_test()
        .outcomes
        .adopt(memoweave_understanding::outcomes::OutcomeCommand {
            operation: JobId::new(),
            logical_action: action_id,
            proposal: memoweave_understanding::WorkEventProposal {
                schema_version: 1,
                proposal_id: action_id,
                episode_id: ep_id,
                thread_id: None,
                project: None,
                actor: None,
                stage: memoweave_understanding::WorkStage::Mentioned,
                level: memoweave_understanding::EvidenceLevel::Reported,
                origin: memoweave_understanding::ObservationOrigin::ImportedMaterial,
                model_generated: true,
                contribution: memoweave_understanding::Contribution::Unknown,
                evidence: vec![memoweave_understanding::FieldEvidence {
                    field: "summary".into(),
                    reference: ev_ref,
                    exact_quote: Some(ev_text.into()),
                }],
                claimed_receipt: None,
                use_scope: UseScope::LongTerm,
            },
            object: None,
            links: vec![],
            epochs: epochs1,
        })
        .unwrap();

    // Generate weekly briefing WITHOUT ever calling kb_query_timeline_impl first!
    let anchor_dec20 = Utc.with_ymd_and_hms(2026, 12, 20, 10, 0, 0).unwrap();
    let (weekly, created_w) = root
        .generate_work_briefing_at("weekly", anchor_dec20)
        .unwrap();
    assert!(created_w);
    assert_eq!(weekly.period_label, "2026-W51");
    assert!(
        weekly.progress_items.iter().any(|p| p.contains("请把Q4预算控制在120万元以内")),
        "voice record missing: {:?}",
        weekly.progress_items
    );
    assert!(
        weekly.progress_items.iter().any(|p| p.contains("Alpha 核心架构升级")),
        "business-dated imported doc must be synced into weekly briefing: {:?}",
        weekly.progress_items
    );
    assert!(
        weekly.progress_items.iter().any(|p| p.contains("doc_updates_nov")),
        "undated 2026-12-19 import batch must appear in weekly briefing: {:?}",
        weekly.progress_items
    );
    assert!(
        weekly
            .progress_items
            .iter()
            .any(|p| p.contains("2026-12-19") && p.contains("Alpha 压测闭环里程碑")),
        "adopted outcome timeline item must appear in weekly briefing: {:?}",
        weekly.progress_items
    );
    // Ensure business-dated doc was NOT double-counted with its import_batch wrapper!
    let alpha_hits = weekly
        .progress_items
        .iter()
        .filter(|p| p.contains("Alpha 核心架构升级") || p.contains("doc_project_alpha"))
        .count();
    assert_eq!(
        alpha_hits, 1,
        "business-dated imported doc must appear ONCE (no import_batch double-counting): {:?}",
        weekly.progress_items
    );
    assert!(
        !weekly
            .progress_items
            .iter()
            .any(|p| p.contains("历史归档方案") || p.contains("doc_ancient")),
        "out-of-range doc must be excluded: {:?}",
        weekly.progress_items
    );
    assert!(
        weekly.deadlines.iter().any(|d| d.contains("2026-12-28")),
        "deadline from synced imported doc must be extracted: {:?}",
        weekly.deadlines
    );

    // Daily briefing on 2026-12-20 must strictly respect date range (0 items from 2026-12-19!)
    let (daily, created_d) = root
        .generate_work_briefing_at("daily", anchor_dec20)
        .unwrap();
    assert!(created_d);
    assert!(
        daily.progress_items.is_empty(),
        "daily briefing for 2026-12-20 must NOT leak 2026-12-19 items: {:?}",
        daily.progress_items
    );
}

#[test]
fn r38_p3_vault_export_strips_trailing_md_extension_and_reimports_idempotently() {
    let (_dir, root) = open_root();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault_str = vault_dir.path().to_string_lossy().into_owned();

    for (title, summary) in [
        ("doc_project_alpha.md", "Alpha 项目设计文档。"),
        ("REPORT.MD", "季度复盘报告。"),
        ("项目方案.Md", "中文后缀混合大小写测试。"),
        ("doc_project_alpha", "与带后缀节点同名碰撞测试。"),
        (".md", "纯扩展名标题回退测试。"),
    ] {
        let _ = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "document".into(),
                    title: title.into(),
                    summary: summary.into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        );
    }

    let DesktopView::KbVaultExported {
        exported_nodes,
        written_files,
        skipped_unchanged,
        ..
    } = ask(
        &root,
        DesktopAction::ExportKbMarkdownVault {
            output_dir: vault_str.clone(),
            include_archived: Some(false),
        },
    )
    else {
        panic!()
    };
    assert_eq!(exported_nodes, 5);
    assert_eq!(written_files, 6); // 5 node .md + README.md
    assert_eq!(skipped_unchanged, 0);

    let nodes_dir = vault_dir.path().join("nodes");
    let names: Vec<String> = std::fs::read_dir(&nodes_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 5, "expected 5 distinct exported files: {names:?}");
    assert!(
        names
            .iter()
            .all(|n| !n.to_ascii_lowercase().ends_with(".md.md")),
        "no exported filename may end with .md.md: {names:?}"
    );
    assert!(nodes_dir.join("doc_project_alpha.md").is_file());
    assert!(nodes_dir.join("REPORT.md").is_file());
    assert!(nodes_dir.join("项目方案.md").is_file());
    assert!(nodes_dir.join("node.md").is_file());

    // Re-export immediately -> 0 written, 6 skipped unchanged
    let DesktopView::KbVaultExported {
        written_files: w2,
        skipped_unchanged: s2,
        ..
    } = ask(
        &root,
        DesktopAction::ExportKbMarkdownVault {
            output_dir: vault_str.clone(),
            include_archived: Some(false),
        },
    )
    else {
        panic!()
    };
    assert_eq!((w2, s2), (0, 6));

    // Incremental re-import -> completely idempotent (0 created, 0 updated, 5 skipped unchanged)!
    let DesktopView::KbVaultImported {
        scanned_files,
        created_nodes,
        updated_nodes,
        created_edges,
        skipped_unchanged: imp_skip,
        ..
    } = ask(
        &root,
        DesktopAction::ImportKbMarkdownVault {
            input_dir: vault_str,
        },
    )
    else {
        panic!()
    };
    assert_eq!(
        (scanned_files, created_nodes, updated_nodes, created_edges, imp_skip),
        (5, 0, 0, 0, 5)
    );
}
