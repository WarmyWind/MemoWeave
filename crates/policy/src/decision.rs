//! Pure decisions. Persisted grants and process controls are separate adapters.
use chrono::{DateTime, Utc};
use memoweave_domain::{Epochs, GrantId, RunId, Validate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Perception,
    Memory,
    Execution,
    Cloud,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Microphone,
    SystemAudio,
    Window,
    File,
    ImportedAudio,
    ImportedImage,
    TextInput,
    MemorySource,
    OutputDirectory,
    Agent,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct Resource {
    pub channel: Channel,
    /// Opaque identity issued by a trusted source/file grant adapter; never a substring path match.
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UseScope {
    LongTerm,
    RunOnly { run_id: RunId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DataRoute {
    LocalProcess,
    PairedDevice { device_id: String },
    External { provider_id: String },
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Capture,
    Persist,
    Parse,
    QueryDisplay,
    ExternalExecute,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Grant {
    pub id: GrantId,
    pub permission: Permission,
    pub resources: BTreeSet<Resource>,
    pub purposes: BTreeSet<String>,
    pub use_scope: UseScope,
    pub external_providers: BTreeSet<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScopeQuery {
    pub stage: Stage,
    pub resource: Resource,
    pub purpose: String,
    pub use_scope: UseScope,
    pub route: DataRoute,
    pub epochs: Epochs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Denial {
    StaleEpoch,
    UnknownRoute,
    UnknownResource,
    MissingGrant,
    ExpiredGrant,
    RevokedGrant,
    WrongRun,
    WrongPurpose,
    WrongProvider,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Decision {
    pub allowed: bool,
    pub epochs: Epochs,
    pub grants: Vec<GrantId>,
    pub missing: Vec<Permission>,
    pub reason: Option<Denial>,
    pub use_scope: UseScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PolicySnapshot {
    pub epochs: Epochs,
    pub grants: Vec<Grant>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PolicyContract {
    pub snapshot: PolicySnapshot,
    pub query: ScopeQuery,
    pub decision: Decision,
}

impl PolicySnapshot {
    pub fn decide(&self, q: &ScopeQuery, now: DateTime<Utc>) -> Decision {
        let mut result = Decision {
            allowed: false,
            epochs: self.epochs.clone(),
            grants: vec![],
            missing: vec![],
            reason: None,
            use_scope: q.use_scope.clone(),
        };
        if self.epochs.validate().is_err()
            || q.epochs.validate().is_err()
            || q.epochs != self.epochs
        {
            result.reason = Some(Denial::StaleEpoch);
            return result;
        }
        if q.route == DataRoute::Unknown {
            result.reason = Some(Denial::UnknownRoute);
            return result;
        }
        if q.resource.id.is_empty() {
            result.reason = Some(Denial::UnknownResource);
            return result;
        }
        let mut needed = BTreeSet::from([match q.stage {
            Stage::Capture => Permission::Perception,
            Stage::Persist | Stage::Parse | Stage::QueryDisplay => Permission::Memory,
            Stage::ExternalExecute => Permission::Execution,
        }]);
        if matches!(q.route, DataRoute::External { .. }) {
            needed.insert(Permission::Cloud);
        }
        for permission in needed {
            let candidates: Vec<_> = self
                .grants
                .iter()
                .filter(|g| g.permission == permission && g.resources.contains(&q.resource))
                .collect();
            let mut last_reason = Denial::MissingGrant;
            let found=candidates.into_iter().find(|g| {
                if g.revoked {last_reason=Denial::RevokedGrant;return false;}
                if g.expires_at.is_some_and(|expiry|now>=expiry) {last_reason=Denial::ExpiredGrant;return false;}
                if !g.purposes.contains(&q.purpose) {last_reason=Denial::WrongPurpose;return false;}
                if let UseScope::RunOnly {run_id}=&g.use_scope
                    && !matches!(&q.use_scope,UseScope::RunOnly {run_id:requested} if requested==run_id) {
                    last_reason=Denial::WrongRun;return false;
                }
                if let DataRoute::External {provider_id}=&q.route
                    && permission==Permission::Cloud&&!g.external_providers.contains(provider_id) {
                    last_reason=Denial::WrongProvider;return false;
                }
                true
            });
            if let Some(grant) = found {
                result.grants.push(grant.id);
            } else {
                result.missing.push(permission);
                result.reason = Some(last_reason);
            }
        }
        result.allowed = result.missing.is_empty();
        result
    }
}

/// Maximum number of recently revoked grants retained in `PolicySnapshot.grants`
/// for short-term audit/diagnostics before older revoked records are pruned.
pub const MAX_RETAINED_REVOKED_GRANTS: usize = 8;

/// Prune already-expired `Permission::Perception` grants and cap retained
/// `revoked == true` grants to the most recent `MAX_RETAINED_REVOKED_GRANTS`
/// entries so long-running profiles never grow `PolicySnapshot.grants` unboundedly.
pub fn compact_grants(grants: &mut Vec<Grant>, now: DateTime<Utc>) {
    grants.retain(|g| {
        !(g.permission == Permission::Perception
            && g.expires_at.is_some_and(|expiry| expiry <= now))
    });
    let revoked_count = grants.iter().filter(|g| g.revoked).count();
    if revoked_count > MAX_RETAINED_REVOKED_GRANTS {
        let mut to_drop = revoked_count - MAX_RETAINED_REVOKED_GRANTS;
        grants.retain(|g| {
            if g.revoked && to_drop > 0 {
                to_drop -= 1;
                false
            } else {
                true
            }
        });
    }
}

/// Mark the matching non-revoked grant as revoked, move it to the tail so it
/// remains inside the recent audit window, and compact stale revoked/expired
/// entries. Returns `true` only if an active grant transitioned to revoked.
pub fn revoke_grant(grants: &mut Vec<Grant>, id: GrantId, now: DateTime<Utc>) -> bool {
    let Some(pos) = grants.iter().position(|g| g.id == id && !g.revoked) else {
        return false;
    };
    let mut revoked = grants.remove(pos);
    revoked.revoked = true;
    grants.push(revoked);
    compact_grants(grants, now);
    true
}

#[cfg(test)]
mod compaction_tests {
    use super::*;
    use chrono::Duration;

    fn sample_grant(permission: Permission, id_suffix: &str, expires_at: Option<DateTime<Utc>>, revoked: bool) -> Grant {
        Grant {
            id: GrantId::new(),
            permission,
            resources: BTreeSet::from([Resource {
                channel: Channel::Window,
                id: format!("root-screen:{id_suffix}"),
            }]),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at,
            revoked,
        }
    }

    #[test]
    fn compact_grants_bounds_revoked_and_prunes_expired_perception_while_preserving_active() {
        let now = Utc::now();
        let mut grants = Vec::new();
        // Add an active long-term memory grant with no expiry.
        let active_mem = sample_grant(Permission::Memory, "kept-mem", None, false);
        let active_mem_id = active_mem.id;
        grants.push(active_mem);

        // Add an expired perception grant (should be dropped).
        let expired_perc = sample_grant(
            Permission::Perception,
            "expired-perc",
            Some(now - Duration::seconds(1)),
            false,
        );
        let expired_perc_id = expired_perc.id;
        grants.push(expired_perc);

        // Add 25 perception grants and revoke each one in order.
        let mut revoked_ids = Vec::new();
        for i in 0..25 {
            let g = sample_grant(
                Permission::Perception,
                &format!("win-{i}"),
                Some(now + Duration::days(180)),
                false,
            );
            let gid = g.id;
            grants.push(g);
            assert!(revoke_grant(&mut grants, gid, now));
            // Second revoke on the same grant must be a no-op.
            assert!(!revoke_grant(&mut grants, gid, now));
            revoked_ids.push(gid);
        }

        // Active memory grant preserved, expired perception removed, revoked capped at window.
        assert!(grants.iter().any(|g| g.id == active_mem_id && !g.revoked));
        assert!(!grants.iter().any(|g| g.id == expired_perc_id));
        let kept_revoked: Vec<GrantId> = grants
            .iter()
            .filter(|g| g.revoked)
            .map(|g| g.id)
            .collect();
        assert_eq!(kept_revoked.len(), MAX_RETAINED_REVOKED_GRANTS);
        assert_eq!(
            kept_revoked,
            revoked_ids[revoked_ids.len() - MAX_RETAINED_REVOKED_GRANTS..]
        );

        // Memory grant with `expires_at: None` stays valid past 180 days (e.g., +3650 days).
        let snap = PolicySnapshot {
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            grants,
        };
        let query = ScopeQuery {
            stage: Stage::QueryDisplay,
            resource: Resource {
                channel: Channel::Window,
                id: "root-screen:kept-mem".into(),
            },
            purpose: "work_memory".into(),
            use_scope: UseScope::LongTerm,
            route: DataRoute::LocalProcess,
            epochs: snap.epochs.clone(),
        };
        assert!(snap.decide(&query, now + Duration::days(365)).allowed);
        assert!(snap.decide(&query, now + Duration::days(3650)).allowed);
    }
}
