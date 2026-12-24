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
