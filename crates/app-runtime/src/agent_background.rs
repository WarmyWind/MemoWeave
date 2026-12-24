//! Explicit consent for scoped long-term excerpts. The marker is a control
//! resource, never a source/data capability; every real source is rechecked.
use crate::profile::LocalProfile;
use memoweave_desktop::{UiError, error};
use memoweave_domain::GrantId;
use memoweave_policy::*;
use std::collections::BTreeSet;
const MEMORY_ID: &str = "7ad02643-0ea8-4bb7-9d36-f344c216b101";
const CLOUD_ID: &str = "7ad02643-0ea8-4bb7-9d36-f344c216b102";
fn grant_id(value: &str) -> GrantId {
    serde_json::from_value(serde_json::json!(value)).expect("fixed valid reserved Root grant UUID")
}
fn marker() -> Resource {
    Resource {
        channel: Channel::MemorySource,
        id: "root-agent-background-consent-v1".into(),
    }
}
fn own(grant: &Grant) -> bool {
    [grant_id(MEMORY_ID), grant_id(CLOUD_ID)].contains(&grant.id)
}
pub(crate) fn consented_provider(snapshot: &PolicySnapshot) -> Option<String> {
    consent_provider(&snapshot.grants)
}
fn consent_provider(grants: &[Grant]) -> Option<String> {
    let valid = |g: &Grant| {
        g.resources.contains(&marker())
            && g.use_scope == UseScope::LongTerm
            && g.purposes.contains("work_question")
            && !g.revoked
            && g.expires_at.is_none_or(|t| chrono::Utc::now() < t)
            && g.external_providers.len() == 1
    };
    let cloud = grants
        .iter()
        .find(|g| g.id == grant_id(CLOUD_ID) && g.permission == Permission::Cloud && valid(g))?;
    grants.iter().find(|g| {
        g.id == grant_id(MEMORY_ID)
            && g.permission == Permission::Memory
            && valid(g)
            && g.external_providers == cloud.external_providers
    })?;
    cloud.external_providers.iter().next().cloned()
}
pub(crate) fn allowed(profile: &LocalProfile, provider: &str) -> bool {
    let Ok(stamp) = profile.policy().cache_stamp() else {
        return false;
    };
    profile
        .policy()
        .decide(
            &ScopeQuery {
                stage: Stage::QueryDisplay,
                resource: marker(),
                purpose: "work_question".into(),
                use_scope: UseScope::LongTerm,
                route: DataRoute::External {
                    provider_id: provider.into(),
                },
                epochs: stamp.epochs.clone(),
            },
            chrono::Utc::now(),
        )
        .is_ok_and(|d| d.allowed)
        && profile.policy().cache_is_current(&stamp)
}
pub(crate) fn grants(
    snapshot: PolicySnapshot,
    provider: Option<&str>,
) -> Result<Vec<Grant>, UiError> {
    // These two IDs are reserved by Root. Refuse a colliding foreign grant.
    if snapshot
        .grants
        .iter()
        .any(|g| own(g) && !g.resources.contains(&marker()))
    {
        return Err(error(
            "background_settings_conflict",
            "背景授权记录需要恢复，请保留资料后重试。",
        ));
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
        .chain(std::iter::once(marker()))
        .collect::<BTreeSet<_>>();
    let mut result = snapshot
        .grants
        .into_iter()
        .filter(|g| !own(g))
        .collect::<Vec<_>>();
    for grant in &mut result {
        if matches!(grant.permission, Permission::Memory | Permission::Cloud)
            && grant.use_scope == UseScope::LongTerm
        {
            grant.resources.remove(&marker());
        }
    }
    result.retain(|g| !g.resources.is_empty());
    if let Some(provider) = provider {
        for (id, permission) in [
            (MEMORY_ID, Permission::Memory),
            (CLOUD_ID, Permission::Cloud),
        ] {
            result.push(Grant {
                id: grant_id(id),
                permission,
                resources: resources.clone(),
                purposes: BTreeSet::from(["work_question".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::from([provider.into()]),
                expires_at: None,
                revoked: false,
            });
        }
    }
    Ok(result)
}
/// New explicitly adopted memory sources inherit only an existing background
/// consent, within the same native CAS as their local-memory grant.
pub(crate) fn extend(grants: &mut [Grant], resource: &Resource) {
    let valid = consent_provider(grants).is_some();
    if valid {
        for grant in grants.iter_mut().filter(|g| {
            own(g) && g.resources.contains(&marker()) && g.use_scope == UseScope::LongTerm
        }) {
            grant.resources.insert(resource.clone());
        }
    }
}
/// Heal existing active long-term phone microphone memory grants that missed
/// background consent inheritance in pre-0.1.18 releases. Runs only when work
/// memory and a complete, live external background consent are already active.
pub(crate) fn extend_missing_phone_grants(
    profile: &LocalProfile,
    devices: impl IntoIterator<Item = memoweave_domain::DeviceId>,
) {
    if !profile.memory_allowed(Stage::QueryDisplay) {
        return;
    }
    let Ok(snapshot) = profile.policy().snapshot() else {
        return;
    };
    if consent_provider(&snapshot.grants).is_none() {
        return;
    }
    let now = chrono::Utc::now();
    let active_memory_resources: BTreeSet<Resource> = snapshot
        .grants
        .iter()
        .filter(|g| {
            g.permission == Permission::Memory
                && g.use_scope == UseScope::LongTerm
                && g.purposes.contains("work_memory")
                && !g.revoked
                && g.expires_at.is_none_or(|t| now < t)
        })
        .flat_map(|g| g.resources.iter().cloned())
        .collect();
    let mut grants = snapshot.grants;
    let mut changed = false;
    for device in devices {
        let resource = memoweave_sync::transfers::phone_microphone(device);
        if !active_memory_resources.contains(&resource) {
            continue;
        }
        let already_covered = grants
            .iter()
            .filter(|g| {
                own(g) && g.resources.contains(&marker()) && g.use_scope == UseScope::LongTerm
            })
            .all(|g| g.resources.contains(&resource));
        if !already_covered {
            extend(&mut grants, &resource);
            changed = true;
        }
    }
    if changed {
        let _ = profile.policy().replace_grants(
            snapshot.epochs.policy,
            grants,
            "heal-paired-phone-background-consent",
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_domain::Epochs;
    fn original(resource: Resource, scope: UseScope) -> Grant {
        Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: BTreeSet::from([resource]),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: scope,
            external_providers: BTreeSet::new(),
            expires_at: None,
            revoked: false,
        }
    }
    fn snapshot(grants: Vec<Grant>) -> PolicySnapshot {
        PolicySnapshot {
            epochs: Epochs {
                policy: 2,
                deletion: 1,
            },
            grants,
        }
    }
    fn query(resource: Resource, provider: &str) -> ScopeQuery {
        ScopeQuery {
            stage: Stage::QueryDisplay,
            resource,
            purpose: "work_question".into(),
            use_scope: UseScope::LongTerm,
            route: DataRoute::External {
                provider_id: provider.into(),
            },
            epochs: Epochs {
                policy: 2,
                deletion: 1,
            },
        }
    }
    #[test]
    fn background_consent_is_provider_bound_preserves_local_grants_and_excludes_temporary_sources()
    {
        let source = Resource {
            channel: Channel::File,
            id: "native-local-source".into(),
        };
        let temporary = Resource {
            channel: Channel::File,
            id: "temporary-source".into(),
        };
        let kept = original(source.clone(), UseScope::LongTerm);
        let r1 = original(
            temporary.clone(),
            UseScope::RunOnly {
                run_id: memoweave_domain::RunId::new(),
            },
        );
        let initial = snapshot(vec![kept.clone(), r1.clone()]);
        assert!(
            !initial
                .decide(&query(source.clone(), "openai"), chrono::Utc::now())
                .allowed
        );
        let enabled = snapshot(grants(initial, Some("openai")).unwrap());
        assert!(enabled.grants.contains(&kept) && enabled.grants.contains(&r1));
        assert_eq!(consented_provider(&enabled).as_deref(), Some("openai"));
        assert!(
            enabled
                .decide(&query(source.clone(), "openai"), chrono::Utc::now())
                .allowed
        );
        assert!(
            !enabled
                .decide(&query(source.clone(), "other-provider"), chrono::Utc::now())
                .allowed
        );
        assert!(
            !enabled
                .decide(&query(temporary, "openai"), chrono::Utc::now())
                .allowed
        );
        let disabled = snapshot(grants(enabled, None).unwrap());
        assert!(disabled.grants.contains(&kept) && disabled.grants.contains(&r1));
        assert!(consented_provider(&disabled).is_none());
        assert!(
            !disabled
                .decide(&query(source, "openai"), chrono::Utc::now())
                .allowed
        );
    }
    #[test]
    fn only_complete_live_existing_consent_extends_to_new_native_sources() {
        let resource = Resource {
            channel: Channel::ImportedImage,
            id: "new-native-selected-file".into(),
        };
        let mut without = vec![];
        extend(&mut without, &resource);
        assert!(without.is_empty());
        let mut enabled = grants(snapshot(vec![]), Some("openai")).unwrap();
        extend(&mut enabled, &resource);
        assert!(
            snapshot(enabled.clone())
                .decide(&query(resource.clone(), "openai"), chrono::Utc::now())
                .allowed
        );
        enabled
            .iter_mut()
            .find(|g| g.id == grant_id(MEMORY_ID))
            .unwrap()
            .revoked = true;
        let other = Resource {
            channel: Channel::File,
            id: "must-not-inherit".into(),
        };
        extend(&mut enabled, &other);
        assert!(
            !snapshot(enabled)
                .decide(&query(other, "openai"), chrono::Utc::now())
                .allowed
        );
    }
    #[test]
    fn extend_missing_phone_grants_heals_only_active_phone_memory_when_consent_is_live() {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        let paired_phone = memoweave_domain::DeviceId::new();
        let unauthorized_phone = memoweave_domain::DeviceId::new();
        let phone_res = memoweave_sync::transfers::phone_microphone(paired_phone);
        let other_phone_res = memoweave_sync::transfers::phone_microphone(unauthorized_phone);
        let epoch0 = profile.policy().snapshot().unwrap().epochs.policy;
        profile
            .policy()
            .replace_grants(
                epoch0,
                vec![
                    original(crate::profile::memory_resource(), UseScope::LongTerm),
                    original(phone_res.clone(), UseScope::LongTerm),
                ],
                "test-seed-local-memory-and-phone",
            )
            .unwrap();
        // Without background consent, healing must be a strict no-op.
        let before_consent_epoch = profile.policy().snapshot().unwrap().epochs.policy;
        extend_missing_phone_grants(&profile, [paired_phone, unauthorized_phone]);
        assert_eq!(
            profile.policy().snapshot().unwrap().epochs.policy,
            before_consent_epoch
        );

        // Enable background consent WITHOUT phone_res (simulating pre-0.1.18 profile state).
        let snap = profile.policy().snapshot().unwrap();
        let mut with_consent = grants(snap.clone(), Some("antigravity")).unwrap();
        for g in &mut with_consent {
            if own(g) {
                g.resources.remove(&phone_res);
            }
        }
        profile
            .policy()
            .replace_grants(snap.epochs.policy, with_consent, "test-simulate-pre-0118")
            .unwrap();
        let broken_snap = profile.policy().snapshot().unwrap();
        let check = |snap: &PolicySnapshot, resource: Resource, provider: &str| {
            snap.decide(
                &ScopeQuery {
                    stage: Stage::QueryDisplay,
                    resource,
                    purpose: "work_question".into(),
                    use_scope: UseScope::LongTerm,
                    route: DataRoute::External {
                        provider_id: provider.into(),
                    },
                    epochs: snap.epochs.clone(),
                },
                chrono::Utc::now(),
            )
            .allowed
        };
        assert!(!check(&broken_snap, phone_res.clone(), "antigravity"));

        // Healing must add paired_phone's active phone_res once and never touch unauthorized_phone.
        extend_missing_phone_grants(&profile, [paired_phone, unauthorized_phone]);
        let healed_snap = profile.policy().snapshot().unwrap();
        assert_eq!(healed_snap.epochs.policy, broken_snap.epochs.policy + 1);
        assert!(check(&healed_snap, phone_res.clone(), "antigravity"));
        assert!(!check(&healed_snap, phone_res, "other-provider"));
        assert!(!check(&healed_snap, other_phone_res, "antigravity"));

        // Second call must be an idempotent no-op with zero policy writes.
        extend_missing_phone_grants(&profile, [paired_phone, unauthorized_phone]);
        assert_eq!(
            profile.policy().snapshot().unwrap().epochs.policy,
            healed_snap.epochs.policy
        );
    }
}
