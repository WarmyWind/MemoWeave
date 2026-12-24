use memoweave_app_runtime::profile::migration::{RebuiltSemantic, RebuiltSources};
use memoweave_domain::SourceRef;
use memoweave_ingestion::{EvidenceRef, SourceRecord};
use memoweave_model_gateway::{LocalProvider, config_for_install};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) const QUESTION: &str = "怎样让用户从搜索结果跳转到具体设置并展开相应的折叠区域？";
pub(super) const TRANSCRIPT_QUESTION: &str = "独立保存的转写里，复核截止日期是哪天？";

pub(super) fn runtime() -> (PathBuf, PathBuf) {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = PathBuf::from(
        std::env::var_os("MEMOWEAVE_BASE_PYTHON")
            .expect("set MEMOWEAVE_BASE_PYTHON to the installed base Python"),
    );
    (workspace, python)
}

pub(super) fn model() -> Arc<LocalProvider> {
    let (workspace, python) = runtime();
    Arc::new(LocalProvider::open(config_for_install(&workspace, python, "embedding")).unwrap())
}

pub(super) fn verify_public(
    rebuilt: &RebuiltSources,
    semantic: &RebuiltSemantic,
    public: &SourceRecord,
) -> EvidenceRef {
    let result = semantic.search(QUESTION, 10).unwrap();
    assert_eq!(result.generation, semantic.receipt.generation.unwrap());
    assert_eq!(result.compared_vectors, semantic.receipt.vectors);
    assert!(
        result
            .hits
            .iter()
            .all(|hit| rebuilt.sources.contains(&hit.reference.source))
    );
    let hit = result
        .hits
        .iter()
        .find(|hit| {
            hit.reference.source == public.source
                && (hit.exact_text.contains("SettingsExpander")
                    || hit.exact_text.contains("SettingsCard"))
        })
        .expect("top ten contains the public PowerToys settings navigation");
    assert_eq!(hit.reference.source_revision, public.revision);
    assert_eq!(
        rebuilt
            .resolve(&hit.reference)
            .unwrap()
            .exact_text
            .as_deref(),
        Some(hit.exact_text.as_str()),
    );
    hit.reference.clone()
}

pub(super) fn verify_subset(
    semantic: &RebuiltSemantic,
    permitted: &[&SourceRef],
    transcript: Option<&SourceRef>,
) {
    let result = semantic.search(TRANSCRIPT_QUESTION, 20).unwrap();
    assert_eq!(result.compared_vectors, semantic.receipt.vectors);
    assert!(!result.hits.is_empty());
    assert!(
        result
            .hits
            .iter()
            .all(|hit| permitted.contains(&&hit.reference.source))
    );
    if let Some(source) = transcript {
        assert!(
            result.hits.iter().any(|hit| &hit.reference.source == source
                && hit.exact_text.contains("复核截止 2026-12-02"))
        );
    }
}
