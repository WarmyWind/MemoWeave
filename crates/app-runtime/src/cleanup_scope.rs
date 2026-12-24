//! Thread-bound internal reads for an exact durable privacy restriction.
//! No external execution, new capture/persistence, or raw-file capability.
use memoweave_domain::{ports::*, *};
use std::cell::RefCell;
thread_local! { static PROFILES:RefCell<Vec<uuid::Uuid>>=const {RefCell::new(Vec::new())}; }
pub(crate) fn permits(profile: uuid::Uuid) -> bool {
    PROFILES.with(|p| p.borrow().last() == Some(&profile))
}
pub(crate) fn run<T>(profile: uuid::Uuid, f: impl FnOnce() -> T) -> T {
    struct Pop;
    impl Drop for Pop {
        fn drop(&mut self) {
            PROFILES.with(|p| {
                p.borrow_mut().pop();
            });
        }
    }
    PROFILES.with(|p| p.borrow_mut().push(profile));
    let _guard = Pop;
    f()
}
pub(crate) struct ScopedParticipant {
    pub inner: std::sync::Arc<dyn LifecycleParticipant>,
    pub profile: uuid::Uuid,
    pub authority: super::lifecycle_registry::LifecycleAuthority,
}
impl LifecycleParticipant for ScopedParticipant {
    fn module_id(&self) -> &'static str {
        self.inner.module_id()
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        self.inner.capabilities()
    }
    fn inspect(&self, c: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        self.inner.inspect(c)
    }
    fn export(
        &self,
        c: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        self.inner.export(c, after, limit)
    }
    fn apply(&self, c: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        if matches!(c.action, LifecycleAction::Delete | LifecycleAction::Exclude) {
            if !(self.authority)(c) {
                return Err(DomainError {
                    code: ErrorCode::NotAuthorized,
                    message_key: "root.cleanup_scope_denied".into(),
                    retryable: false,
                    trace_id: c.operation_id,
                    field: None,
                });
            }
            run(self.profile, || self.inner.apply(c))
        } else {
            self.inner.apply(c)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn internal_reads_are_profile_bound_not_inherited_and_removed_on_unwind() {
        let a = uuid::Uuid::new_v4();
        let b = uuid::Uuid::new_v4();
        assert!(!permits(a));
        run(a, || {
            assert!(permits(a));
            assert!(!permits(b));
            assert!(!std::thread::spawn(move || permits(a)).join().unwrap());
            run(b, || {
                assert!(!permits(a));
                assert!(permits(b));
            });
            assert!(permits(a));
        });
        assert!(!permits(a));
        let result = std::panic::catch_unwind(|| run(a, || panic!("controlled cleanup unwind")));
        assert!(result.is_err());
        assert!(!permits(a));
    }
}
