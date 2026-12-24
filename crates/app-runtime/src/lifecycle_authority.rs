//! Bounded, process-local Root approvals. Durable restriction retries are
//! authorized separately by LIF's exact stored command, never by stale grants.
use memoweave_domain::{ports::*, *};
use memoweave_lifecycle::{LifecycleError, LifecyclePreview};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
pub type CurrentLifecycleEpochs = Arc<dyn Fn() -> Option<Epochs> + Send + Sync>;
pub type StoredCleanup = Arc<dyn Fn(&LifecycleCommand) -> bool + Send + Sync>;
struct Approval {
    operation: RunId,
    action: LifecycleAction,
    scope: AccessScope,
    artifacts: LifecycleArtifacts,
    preview_hash: String,
    deadline: Instant,
}
fn preview_hash(preview: &LifecyclePreview) -> Result<String, LifecycleError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(preview).map_err(|_| LifecycleError::Invalid)?)
    ))
}
pub struct RootLifecycleAuthority {
    current: CurrentLifecycleEpochs,
    cleanup: StoredCleanup,
    approvals: Mutex<BTreeMap<GrantId, Approval>>,
    clock: Arc<dyn Fn() -> Instant + Send + Sync>,
}
impl RootLifecycleAuthority {
    pub fn new(current: CurrentLifecycleEpochs, cleanup: StoredCleanup) -> Arc<Self> {
        Arc::new(Self {
            current,
            cleanup,
            approvals: Mutex::new(BTreeMap::new()),
            clock: Arc::new(Instant::now),
        })
    }
    /// Trusted native user-command adapter only. Preview must be produced from
    /// the actual Root inventory; no IPC/model supplied preview is accepted.
    pub fn approve(
        &self,
        preview: &LifecyclePreview,
        action: LifecycleAction,
    ) -> Result<AccessScope, LifecycleError> {
        if preview.targets.is_empty()
            || preview.targets.len() > 10000
            || (self.current)().as_ref() != Some(&preview.epochs)
        {
            return Err(LifecycleError::Stale);
        }
        let now = (self.clock)();
        let mut approvals = self
            .approvals
            .lock()
            .map_err(|_| LifecycleError::Persistence)?;
        approvals.retain(|_, a| a.deadline > now);
        if approvals.len() >= 64 {
            return Err(LifecycleError::Invalid);
        }
        let scope = AccessScope {
            grant_id: GrantId::new(),
            epochs: preview.epochs.clone(),
            allowed_sources: preview.targets.clone(),
            purpose: "explicit_privacy_control".into(),
        };
        approvals.insert(
            scope.grant_id,
            Approval {
                operation: preview.operation_id,
                action,
                scope: scope.clone(),
                artifacts: preview.artifacts.clone(),
                preview_hash: preview_hash(preview)?,
                deadline: now + Duration::from_secs(600),
            },
        );
        Ok(scope)
    }
    pub fn allows(&self, c: &LifecycleCommand) -> bool {
        let Some(current) = (self.current)() else {
            return false;
        };
        if c.scope.epochs.policy > current.policy {
            return false;
        }
        if matches!(c.action, LifecycleAction::Delete | LifecycleAction::Exclude)
            && (self.cleanup)(c)
        {
            return true;
        }
        if c.scope.epochs != current {
            return false;
        }
        self.approvals.lock().is_ok_and(|rows| {
            rows.get(&c.scope.grant_id).is_some_and(|a| {
                a.deadline > (self.clock)()
                    && a.operation == c.operation_id
                    && std::mem::discriminant(&a.action) == std::mem::discriminant(&c.action)
                    && a.artifacts == c.artifacts
                    && a.scope.epochs == c.scope.epochs
                    && a.scope.allowed_sources == c.targets
                    && a.scope.allowed_sources == c.scope.allowed_sources
                    && a.scope.purpose == c.scope.purpose
            })
        })
    }
    pub fn approves_preview(&self, p: &LifecyclePreview, s: &AccessScope) -> bool {
        let Some(current) = (self.current)() else {
            return false;
        };
        if p.epochs.policy != current.policy
            || s.epochs != p.epochs
            || current.deletion < p.epochs.deletion
            || current.deletion - p.epochs.deletion > 1
        {
            return false;
        }
        let expected = if matches!(
            p.selector,
            memoweave_lifecycle::LifecycleSelector::RevokeMemory { .. }
        ) {
            LifecycleAction::Exclude
        } else {
            LifecycleAction::Delete
        };
        self.approvals.lock().is_ok_and(|rows| {
            rows.get(&s.grant_id).is_some_and(|a| {
                a.deadline > (self.clock)()
                    && a.operation == p.operation_id
                    && Some(&a.preview_hash) == preview_hash(p).ok().as_ref()
                    && serde_json::to_value(&a.scope).ok() == serde_json::to_value(s).ok()
                    && std::mem::discriminant(&a.action) == std::mem::discriminant(&expected)
            })
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_lifecycle::{LifecycleSelector, ScopeInventory, SourceMembership};
    #[test]
    fn monotonic_deadline_expires_authority_and_prunes_capacity() {
        let base = Instant::now();
        let time = Arc::new(Mutex::new(base));
        let clock = time.clone();
        let book = RootLifecycleAuthority {
            current: Arc::new(|| {
                Some(Epochs {
                    policy: 1,
                    deletion: 1,
                })
            }),
            cleanup: Arc::new(|_| false),
            approvals: Mutex::new(BTreeMap::new()),
            clock: Arc::new(move || *clock.lock().unwrap()),
        };
        let source = SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let i = ScopeInventory {
            revision: 1,
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            sources: vec![SourceMembership {
                source: source.clone(),
                use_scope: Some(memoweave_policy::UseScope::LongTerm),
                canonical_group: "expiry-control".into(),
                event_ids: vec![],
            }],
            copies: vec![],
        };
        let p = i
            .preview(RunId::new(), LifecycleSelector::OneSource { source })
            .unwrap();
        let s = book.approve(&p, LifecycleAction::Export).unwrap();
        let c = LifecycleCommand {
            operation_id: p.operation_id,
            action: LifecycleAction::Export,
            scope: s,
            targets: p.targets.clone(),
            artifacts: p.artifacts.clone(),
        };
        assert!(book.allows(&c));
        for _ in 1..64 {
            book.approve(&p, LifecycleAction::Export).unwrap();
        }
        *time.lock().unwrap() = base + Duration::from_secs(601);
        assert!(!book.allows(&c));
        book.approve(&p, LifecycleAction::Export).unwrap();
        assert_eq!(book.approvals.lock().unwrap().len(), 1);
    }
}
