//! An explicit, configuration-bound background import consent, independent of
//! permission to send related excerpts during an interactive question.
use crate::{desktop_llm::DesktopLlm, profile::LocalProfile};
use memoweave_desktop::{DesktopView, UiError, error};
use memoweave_ingestion::SourceRecord;
use memoweave_model_gateway::llm_settings::{LlmChoice, LlmRoute};
use memoweave_policy::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
const MEMORY_ID: &str = "7ad02643-0ea8-4bb7-9d36-f344c216b111";
const CLOUD_ID: &str = "7ad02643-0ea8-4bb7-9d36-f344c216b112";
const PURPOSE: &str = "organize_imports";
fn own(g: &Grant) -> bool {
    [MEMORY_ID, CLOUD_ID]
        .iter()
        .any(|id| g.id.to_string() == *id)
}
fn marker(revision: u64, choice: &LlmChoice) -> Resource {
    Resource {
        channel: Channel::MemorySource,
        id: format!(
            "root-import-memory-v1:{revision}:{:x}",
            Sha256::digest(serde_json::to_vec(choice).expect("choice serializes"))
        ),
    }
}
fn provider(choice: &LlmChoice) -> Option<String> {
    (choice.route != LlmRoute::Loopback).then(|| {
        format!(
            "pi-import:{:x}",
            Sha256::digest(serde_json::to_vec(choice).expect("choice serializes"))
        )
    })
}
fn failed() -> UiError {
    error(
        "import_memory_consent_unavailable",
        "后台整理设置暂不可用，请刷新模型与工作记忆设置。",
    )
}
fn decide(profile: &LocalProfile, llm: &DesktopLlm, resource: Option<Resource>) -> bool {
    let Ok((settings, _, _)) = llm.snapshot() else {
        return false;
    };
    let Some(choice) = settings.choice else {
        return false;
    };
    let Ok(stamp) = profile.policy().cache_stamp() else {
        return false;
    };
    let route = provider(&choice).map_or(DataRoute::LocalProcess, |provider_id| {
        DataRoute::External { provider_id }
    });
    profile.memory_allowed(Stage::Persist)
        && profile.memory_allowed(Stage::QueryDisplay)
        && profile
            .policy()
            .decide(
                &ScopeQuery {
                    stage: Stage::QueryDisplay,
                    resource: resource.unwrap_or_else(|| marker(settings.revision, &choice)),
                    purpose: PURPOSE.into(),
                    use_scope: UseScope::LongTerm,
                    route,
                    epochs: stamp.epochs.clone(),
                },
                chrono::Utc::now(),
            )
            .is_ok_and(|d| d.allowed)
        && profile.policy().cache_is_current(&stamp)
}
pub(crate) fn allowed(profile: &LocalProfile, llm: &DesktopLlm) -> bool {
    decide(profile, llm, None)
}
pub(crate) fn source_allowed(
    profile: &LocalProfile,
    llm: &DesktopLlm,
    source: &SourceRecord,
) -> bool {
    allowed(profile, llm)
        && source.use_scope == UseScope::LongTerm
        && decide(profile, llm, Some(source.resource.clone()))
}
pub(crate) fn view(profile: &LocalProfile, llm: &DesktopLlm) -> Result<DesktopView, UiError> {
    let (settings, _, _) = llm.snapshot()?;
    Ok(DesktopView::ImportMemorySettings {
        enabled: allowed(profile, llm),
        requires_external: settings
            .choice
            .as_ref()
            .is_some_and(|c| c.route != LlmRoute::Loopback),
        model_revision: settings.revision,
    })
}
pub(crate) fn set(
    profile: &LocalProfile,
    llm: &DesktopLlm,
    enabled: bool,
    expected_policy: u64,
    expected_model_revision: u64,
) -> Result<DesktopView, UiError> {
    let (settings, _, _) = llm.snapshot()?;
    if settings.revision != expected_model_revision {
        return Err(error(
            "llm_configuration_changed",
            "模型配置已变化，请刷新后重试。",
        ));
    }
    let snapshot = profile.policy().snapshot().map_err(|_| failed())?;
    if snapshot.epochs.policy != expected_policy {
        return Err(error("settings_changed", "授权已变化，请刷新后重试。"));
    }
    if enabled && !profile.memory_allowed(Stage::Persist) {
        return Err(error(
            "memory_not_enabled",
            "请先开启工作记忆，再开启自动整理。",
        ));
    }
    if snapshot.grants.iter().any(|g| {
        own(g)
            && !g
                .resources
                .iter()
                .any(|r| r.id.starts_with("root-import-memory-v1:"))
    }) {
        return Err(failed());
    }
    let resources = snapshot
        .grants
        .iter()
        .filter(|g| {
            g.permission == Permission::Memory
                && g.use_scope == UseScope::LongTerm
                && g.purposes.contains("work_memory")
                && !g.revoked
                && g.expires_at.is_none_or(|t| chrono::Utc::now() < t)
        })
        .flat_map(|g| g.resources.iter().cloned())
            .filter(|r|matches!(r.channel,Channel::File|Channel::ImportedAudio|Channel::ImportedImage))
        .collect::<BTreeSet<_>>();
    let mut grants = snapshot
        .grants
        .into_iter()
        .filter(|g| !own(g))
        .collect::<Vec<_>>();
    if enabled {
        let choice = settings
            .choice
            .as_ref()
            .ok_or_else(|| error("llm_not_configured", "请先配置整理资料使用的模型。"))?;
        let mut resources = resources;
        resources.insert(marker(settings.revision, choice));
        for (id, permission) in [
            (MEMORY_ID, Permission::Memory),
            (CLOUD_ID, Permission::Cloud),
        ] {
            if permission == Permission::Cloud && choice.route == LlmRoute::Loopback {
                continue;
            }
            grants.push(Grant {
                id: serde_json::from_value(serde_json::json!(id)).expect("reserved UUID"),
                permission,
                resources: resources.clone(),
                purposes: BTreeSet::from([PURPOSE.into()]),
                use_scope: UseScope::LongTerm,
                external_providers: provider(choice).into_iter().collect(),
                expires_at: None,
                revoked: false,
            });
        }
    }
    profile
        .policy()
        .replace_grants(
            expected_policy,
            grants,
            "explicit-import-memory-organization",
        )
        .map_err(|_| failed())?;
    view(profile, llm)
}
/// Called only with a new explicitly adopted LTM file's local-memory grant.
pub(crate) fn extend(grants: &mut [Grant], resource: &Resource) {
    for grant in grants.iter_mut().filter(|g| {
        own(g) && g.use_scope == UseScope::LongTerm && g.purposes.contains(PURPOSE) && !g.revoked
    }) {
        grant.resources.insert(resource.clone());
    }
}
