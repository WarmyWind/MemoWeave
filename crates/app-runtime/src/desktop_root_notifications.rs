//! Session-local technical notices. No source text or exception strings.
use super::*;
use memoweave_notifications::{Action, Category, State, Title};
impl DesktopRoot {
    pub(super) fn work_notice_id(&self, source: &SourceRef, revision: &RevisionRef) -> RunId {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(
            serde_json::to_vec(&("source-work-analysis", source, revision))
                .expect("native identifiers serialize"),
        );
        let mut bytes: [u8; 16] = digest[..16].try_into().expect("sha256 prefix");
        bytes[6] = (bytes[6] & 15) | 0x50;
        bytes[8] = (bytes[8] & 63) | 0x80;
        RunId::try_from(uuid::Uuid::from_bytes(bytes)).expect("versioned UUID")
    }
    pub(super) fn notice_stopping(&self, task: RunId) -> bool {
        self.notifications
            .lock()
            .is_ok_and(|c| matches!(c.state(task), Some(State::Cancelling | State::Cancelled)))
    }
    pub(super) fn stop_notice(&self, task: RunId, pending: bool) {
        if let Ok(mut center) = self.notifications.lock() {
            let _ = center.request_stop(task, pending);
        }
    }
    pub(super) fn notify(
        &self,
        task: RunId,
        category: Category,
        title: Title,
        state: State,
        action: Option<Action>,
    ) {
        if let Ok(mut center) = self.notifications.lock() {
            let _ = center.update(task, category, title, state, action);
        }
    }
    pub(super) fn notification_snapshot(&self) -> Result<DesktopView, UiError> {
        Ok(DesktopView::Notifications {
            snapshot: self
                .notifications
                .lock()
                .map_err(|_| unavailable())?
                .snapshot(),
        })
    }
    pub(super) fn persist_notification_acks(
        profile: &LocalProfile,
        center: &memoweave_notifications::Center,
    ) {
        if let Ok(doc) = profile.protected_document("notifications-ack.aead", "desktop-notices-ack-v1")
            && let Ok(bytes) = serde_json::to_vec(&center.export_acks())
        {
            let _ = doc.write(&bytes);
        }
    }
    pub(super) fn load_notification_acks(
        profile: &LocalProfile,
    ) -> std::collections::BTreeMap<RunId, (u32, bool, bool)> {
        let Ok(doc) = profile.protected_document("notifications-ack.aead", "desktop-notices-ack-v1")
        else {
            return Default::default();
        };
        match doc.read() {
            Ok(Some(bytes)) => serde_json::from_slice(&bytes).unwrap_or_default(),
            _ => Default::default(),
        }
    }
    pub(super) fn acknowledge_notification(
        &self,
        id: RunId,
        dismiss: bool,
    ) -> Result<DesktopView, UiError> {
        let mut center = self.notifications.lock().map_err(|_| unavailable())?;
        center
            .acknowledge(id, dismiss)
            .map_err(|_| error("notice_not_found", "这条通知已不存在，请刷新。"))?;
        Self::persist_notification_acks(&self.profile, &center);
        Ok(DesktopView::Notifications {
            snapshot: center.snapshot(),
        })
    }
}
