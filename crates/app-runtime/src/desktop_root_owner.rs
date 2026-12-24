//! Explicit user's catalog identity. No generated role or speaker binding.
use super::*;
use memoweave_memory::{Entity, EntityKind};
impl DesktopRoot {
    pub(super) fn owner_profile(&self) -> Result<DesktopView, UiError> {
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        if stamp.epochs.deletion != self.lifecycle.deletion_epoch() {
            return Err(unavailable());
        }
        let editable = self.profile.memory_allowed(Stage::Persist)
            && self.profile.memory_allowed(Stage::QueryDisplay);
        let entry = if editable {
            self.modules
                .memory
                .entity_if_present(self.profile.identity().owner)
                .map_err(|_| unavailable())?
        } else {
            None
        };
        if entry.as_ref().is_some_and(|e| {
            e.entity.kind != EntityKind::Person || e.entity.redirected_to.is_some()
        }) || !self.profile.policy().cache_is_current(&stamp)
        {
            return Err(unavailable());
        }
        Ok(DesktopView::OwnerProfile {
            profile: OwnerProfile {
                display_name: entry.as_ref().map(|e| e.entity.name.clone()),
                revision: entry.map(|e| e.revision),
                policy_revision: stamp.epochs.policy,
                editable,
            },
        })
    }
    pub(super) fn set_owner_profile(
        &self,
        name: &str,
        expected: Option<&RevisionRef>,
        policy_revision: u64,
    ) -> Result<DesktopView, UiError> {
        if !valid_owner_name(name)
            || expected.is_some_and(|r| {
                r.entity_id != self.profile.identity().owner
                    || r.number == 0
                    || r.number > MAX_WIRE_INTEGER
            })
        {
            return Err(error("invalid_request", "称呼或资料版本无效。"));
        }
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        if stamp.epochs.policy != policy_revision
            || stamp.epochs.deletion != self.lifecycle.deletion_epoch()
            || !self.profile.memory_allowed(Stage::Persist)
        {
            return Err(error("profile_unavailable", "请先开启工作记忆并刷新设置。"));
        }
        let current = self
            .modules
            .memory
            .entity_if_present(self.profile.identity().owner)
            .map_err(|_| unavailable())?;
        if current.as_ref().map(|e| &e.revision) != expected {
            return Err(error("profile_changed", "称呼已变化，请刷新设置后重试。"));
        }
        if current.as_ref().is_some_and(|e| {
            e.entity.kind != EntityKind::Person || e.entity.redirected_to.is_some()
        }) {
            return Err(unavailable());
        }
        if current
            .as_ref()
            .is_some_and(|e| e.entity.name == name.trim())
        {
            return self.owner_profile();
        }
        // Withdraw contexts using the previous catalog revision before mutation.
        self.invalidate_chat()?;
        self.context_builder
            .invalidate()
            .map_err(|_| unavailable())?;
        self.modules
            .context
            .invalidate_all()
            .map_err(|_| unavailable())?;
        self.works
            .cancel_all_and_wait(Duration::from_millis(500))
            .map_err(|_| {
                error(
                    "profile_cleanup_pending",
                    "旧处理仍在退出，请稍后重试保存称呼。",
                )
            })?;
        let live = || {
            self.profile.policy().cache_is_current(&stamp)
                && stamp.epochs.deletion == self.lifecycle.deletion_epoch()
                && self.profile.memory_allowed(Stage::Persist)
        };
        let clean_name = name.trim();
        let saved = match expected {
            Some(revision) => self.modules.memory.rename_entity_guarded(
                revision,
                clean_name.into(),
                stamp.epochs.clone(),
                live,
            ),
            None => self.modules.memory.create_entity_guarded(
                Entity {
                    id: self.profile.identity().owner,
                    kind: EntityKind::Person,
                    name: clean_name.into(),
                    scope_project: None,
                    aliases: vec![],
                    redirected_to: None,
                },
                stamp.epochs.clone(),
                live,
            ),
        };
        saved.map_err(|_| error("profile_changed", "称呼或授权已变化，请刷新设置后重试。"))?;
        // Bind & merge any existing Person entity with the exact same name into owner_id
        // so setting owner nickname NEVER spawns a duplicate `林知微 (本人档案)` node!
        let owner_id = self.profile.identity().owner;
        if let Ok(found) = self.modules.memory.find_entities(clean_name, None) {
            let meta = self.load_confirmed_people_meta();
            for other in found {
                if other.entity.kind == EntityKind::Person
                    && other.entity.id != owner_id
                    && other.entity.redirected_to.is_none()
                    && other.entity.name.eq_ignore_ascii_case(clean_name)
                {
                    if let Some((ident, role)) = meta.get(&other.entity.id.to_string()) {
                        self.save_confirmed_person_meta(owner_id, ident.as_deref(), role.as_deref());
                    }
                    let _ = self.modules.memory.merge_entities(
                        &other.revision,
                        owner_id,
                        stamp.epochs.clone(),
                    );
                    let _ = self.kb.record_merges(
                        &format!("entity:{owner_id}"),
                        &[(format!("entity:{}", other.entity.id), other.entity.name)],
                    );
                }
            }
        }
        self.owner_profile()
    }
}
