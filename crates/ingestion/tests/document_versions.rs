use memoweave_domain::*;
use memoweave_ingestion::document_version_rules::*;
use sha2::{Digest, Sha256};
fn input(name: &str, text: &str) -> VersionInput {
    let identity = filename_identity(name).unwrap();
    let fp = fingerprint(text, true);
    VersionInput {
        member: VersionMember {
            source: SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            },
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 2,
            },
            name: name.into(),
            byte_sha256: format!("{:x}", Sha256::digest(format!("{name}:{text}"))),
            modified_at: None,
            filename_version: identity.marker.clone(),
            embedded_history: HistoryAvailability::Unknown,
            text_complete: fp.complete,
        },
        identity,
        fingerprint: fp,
    }
}
fn body(amount: &str) -> String {
    format!(
        "灯塔项目验收预算方案。项目团队需要保留原始凭证和每一版的内容，审核范围包括材料采购、设备运行、交接资料和最终验收。当前预算为{amount}万元。本资料用于项目资料核对，是否最终采用需要工作负责人确认，文件名和最后修改时间均不能替代采用记录。"
    )
}
#[test]
fn explicit_suffixes_preserve_business_ids_and_do_not_adopt_final_label() {
    let name = filename_identity("合同2026-101_第2版_最终稿.docx").unwrap();
    assert_eq!(name.stem, "合同2026-101");
    let marker = name.marker.unwrap();
    assert_eq!(marker.ordinal, Some(vec![2]));
    assert_eq!(marker.stated_stage.as_deref(), Some("最终稿"));
    assert_eq!(
        filename_identity("项目_2025.docx").unwrap().stem,
        "项目_2025"
    );
    assert_eq!(
        filename_identity("项目_2026.docx").unwrap().stem,
        "项目_2026"
    );
    assert_eq!(filename_identity("arrival.pdf").unwrap().marker, None);
    assert_eq!(
        filename_identity("方案V1.2.docx")
            .unwrap()
            .marker
            .unwrap()
            .ordinal,
        Some(vec![1, 2])
    );
    assert_eq!(filename_identity("plan-v1.2.txt").unwrap().stem, "plan");
}
#[test]
fn five_versions_have_explicit_candidate_edges_without_chronology_assumption() {
    let items: Vec<_> = (1..=5)
        .map(|n| input(&format!("项目/方案_v{n}.txt"), &body(&n.to_string())))
        .collect();
    let mut relations = vec![];
    for i in 0..items.len() {
        for j in i + 1..items.len() {
            relations.push(assess(&items[i], &items[j]).unwrap());
        }
    }
    assert_eq!(relations.len(), 10);
    assert!(
        relations
            .iter()
            .all(|r| r.kind == RelationKind::PossibleVersion
                && r.strength == EvidenceStrength::StrongCandidate)
    );
    assert!(
        relations
            .iter()
            .all(|r| r.reasons.contains(&VersionReason::ExplicitFilenameVersion))
    );
    assert!(
        items
            .iter()
            .all(|i| i.member.embedded_history == HistoryAvailability::Unknown)
    );
}
#[test]
fn same_names_and_other_directories_do_not_merge_unrelated_documents() {
    let a = input("采购/方案.txt", &body("3"));
    let b = input(
        "培训/方案.txt",
        &"软件培训课程安排包含数据库索引、线程同步和用户界面测试。".repeat(8),
    );
    assert!(assess(&a, &b).is_none());
    let related = input("另一个项目/方案.txt", &body("4"));
    let relation = assess(&a, &related).unwrap();
    assert_eq!(relation.kind, RelationKind::PossiblyRelated);
    assert_eq!(relation.strength, EvidenceStrength::Tentative);
    assert!(
        relation
            .reasons
            .contains(&VersionReason::DifferentDirectories)
    );
}
#[test]
fn bytes_and_readable_text_equality_are_separate_from_version_candidates() {
    let a = input("old.docx", &body("1.00"));
    let mut copy = input("another-name.docx", &body("1.00"));
    copy.member.byte_sha256 = a.member.byte_sha256.clone();
    assert_eq!(
        assess(&a, &copy).unwrap().kind,
        RelationKind::IdenticalBytes
    );
    copy.member.byte_sha256 = "a".repeat(64);
    assert_eq!(
        assess(&a, &copy).unwrap().kind,
        RelationKind::SameReadableText
    );
    let changed = input("old_v2.docx", &body("100"));
    assert_eq!(
        assess(&a, &changed).unwrap().kind,
        RelationKind::PossibleVersion
    );
    assert_ne!(a.fingerprint.text_sha256, changed.fingerprint.text_sha256);
}
#[test]
fn truncated_or_partial_text_never_claims_full_readable_equality() {
    let long = "这一段是明确编写的共同前缀和背景文字。".repeat(2200);
    let a = input("方案_v1.txt", &format!("{long}预算为1万元"));
    let b = input("方案_v2.txt", &format!("{long}预算为9万元"));
    assert!(!a.fingerprint.complete);
    assert_eq!(
        a.fingerprint.bottom_grams.len(),
        b.fingerprint.bottom_grams.len()
    );
    let relation = assess(&a, &b).unwrap();
    assert_eq!(relation.kind, RelationKind::PossibleVersion);
    assert_eq!(relation.strength, EvidenceStrength::Tentative);
    assert!(relation.reasons.contains(&VersionReason::PartialText));
}
#[test]
fn sample_size_is_bounded_and_invalid_or_same_source_is_not_a_relationship() {
    let text = (0..50000).map(|n| format!("记录{n} ")).collect::<String>();
    let mut a = input("方案_v1.md", &text);
    assert!(a.fingerprint.bottom_grams.len() <= 512);
    assert!(a.fingerprint.characters <= 32768);
    assert!(assess(&a, &a).is_none());
    let mut other = a.clone();
    other.member.source.stream_id = StreamId::new();
    a.fingerprint.algorithm = "unverified-format".into();
    assert!(assess(&a, &other).is_none());
    assert!(filename_identity("bad\nname.docx").is_none());
}
