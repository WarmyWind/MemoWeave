//! Opt-in reminders. TSK owns durable generation claims; this owner keeps only
//! opaque delivery metadata, and never stores a task title in the toast ledger.
use crate::profile::LocalProfile;
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_notifications::windows_toast::{
    self, ToastDelivery, ToastEvent, ToastTitle, WindowsToast,
};
use memoweave_notifications::{SharedCenter, State};
use memoweave_policy::{Stage, UseScope};
use memoweave_storage::ProtectedDocument;
use memoweave_tasks::{ReminderClock, ReminderService, TaskRecord, TaskRepository, TaskState};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    token: RunId,
    key: String,
    target: Option<(EntityId, u64)>,
    scheduled: TimeMark,
    until_ms: i64,
    date_only: bool,
    outcome_unknown: bool,
    state: Delivery,
    read: bool,
    dismissed: bool,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Delivery {
    Pending,
    AcceptedBySystem,
    Blocked,
    Unavailable,
    Unknown,
}
impl Delivery {
    fn label(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::AcceptedBySystem => "accepted_by_system",
            Self::Blocked => "blocked",
            Self::Unavailable => "unavailable",
            Self::Unknown => "unknown",
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    schema_version: u32,
    revision: u64,
    enabled: bool,
    rows: Vec<Row>,
    #[serde(default)]
    omitted: u64,
}
fn failed() -> UiError {
    error(
        "reminder_unavailable",
        "提醒暂时不可用，请在待办中核对；原记录未被修改。",
    )
}
fn stale() -> UiError {
    error(
        "reminder_target_unavailable",
        "这条提醒已过期或记录已变化，请从当前待办重新核对。",
    )
}
pub(crate) struct DesktopReminders {
    foreground: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    profile: Arc<LocalProfile>,
    tasks: Arc<TaskRepository>,
    center: SharedCenter,
    document: ProtectedDocument,
    state: Mutex<Stored>,
    serial: Mutex<()>,
    enabled: Arc<AtomicBool>,
    service: ReminderService,
    native: Mutex<Option<WindowsToast>>,
    cursor: Mutex<Option<EntityId>>,
    activation: Mutex<VecDeque<RunId>>,
    stop: AtomicBool,
    worker: Mutex<Option<JoinHandle<()>>>,
    clock: ReminderClock,
    task_edits: Arc<Mutex<()>>,
}
impl DesktopReminders {
    pub fn start(
        profile: Arc<LocalProfile>,
        tasks: Arc<TaskRepository>,
        center: SharedCenter,
        task_edits: Arc<Mutex<()>>,
    ) -> Result<Arc<Self>, UiError> {
        Self::start_clock(
            profile,
            tasks,
            center,
            Arc::new(crate::desktop_root::now),
            task_edits,
        )
    }
    fn start_clock(
        profile: Arc<LocalProfile>,
        tasks: Arc<TaskRepository>,
        center: SharedCenter,
        clock: ReminderClock,
        task_edits: Arc<Mutex<()>>,
    ) -> Result<Arc<Self>, UiError> {
        let document = profile
            .protected_document("system-reminders.aead", "NTF-reminders-v1")
            .map_err(|_| failed())?;
        let state = match document.read().map_err(|_| failed())? {
            None => Stored {
                schema_version: 1,
                revision: 1,
                enabled: false,
                rows: vec![],
                omitted: 0,
            },
            Some(raw) => {
                if raw.len() > 512 * 1024 {
                    return Err(failed());
                }
                let mut stored: Stored = serde_json::from_slice(&raw).map_err(|_| failed())?;
                if stored.schema_version != 1
                    || stored.revision == 0
                    || stored.revision > MAX_WIRE_INTEGER
                    || stored.rows.len() > 200
                    || stored.rows.iter().any(|r| {
                        r.key.len() > 256 || r.until_ms < r.scheduled.utc.timestamp_millis()
                    })
                {
                    return Err(failed());
                }
                for row in &mut stored.rows {
                    if matches!(row.state, Delivery::Pending) {
                        row.state = Delivery::Unknown;
                    }
                }
                stored
            }
        };
        let enabled = Arc::new(AtomicBool::new(state.enabled));
        let active = enabled.clone();
        let access = profile.clone();
        let epochs = profile.clone();
        let service = ReminderService::new(
            tasks.clone(),
            profile
                .storage()
                .module_writer("TSK")
                .map_err(|_| failed())?,
            profile.storage().read_view(),
            clock.clone(),
            Arc::new(move |task, _| {
                active.load(Ordering::Acquire)
                    && task.assignee == Some(access.identity().owner)
                    && access.memory_allowed(Stage::QueryDisplay)
                    && access.memory_allowed(Stage::Persist)
            }),
            Arc::new(move || {
                epochs
                    .policy()
                    .cache_stamp()
                    .map(|s| s.epochs)
                    .unwrap_or(Epochs {
                        policy: 0,
                        deletion: 0,
                    })
            }),
            (9, 0),
        )
        .map_err(|_| failed())?;
        let owner = Arc::new(Self {
            foreground: Mutex::new(None),
            profile,
            tasks,
            center,
            document,
            state: Mutex::new(state),
            serial: Mutex::new(()),
            enabled,
            service,
            native: Mutex::new(None),
            cursor: Mutex::new(None),
            activation: Mutex::new(VecDeque::new()),
            stop: AtomicBool::new(false),
            worker: Mutex::new(None),
            clock,
            task_edits,
        });
        if owner.enabled.load(Ordering::Acquire) {
            let _ = owner.configure_native();
        }
        let weak = Arc::downgrade(&owner);
        let worker = std::thread::Builder::new()
            .name("task-due-reminders".into())
            .spawn(move || {
                loop {
                    let Some(owner) = weak.upgrade() else { break };
                    if owner.stop.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = owner.tick();
                    drop(owner);
                    for _ in 0..20 {
                        std::thread::sleep(Duration::from_millis(50));
                        if weak
                            .upgrade()
                            .is_none_or(|s| s.stop.load(Ordering::Acquire))
                        {
                            return;
                        }
                    }
                }
            })
            .map_err(|_| failed())?;
        *owner.worker.lock().map_err(|_| failed())? = Some(worker);
        Ok(owner)
    }
    fn save(&self, next: &Stored) -> Result<(), UiError> {
        let raw = serde_json::to_vec(next).map_err(|_| failed())?;
        if raw.len() > 512 * 1024 {
            return Err(failed());
        }
        self.document.write(&raw).map_err(|_| failed())
    }
    fn configure_native(&self) -> Result<(), UiError> {
        if !self.enabled.load(Ordering::Acquire) {
            return Err(failed());
        }
        let id = RunId::try_from(self.profile.identity().profile).map_err(|_| failed())?;
        windows_toast::register(
            id,
            &std::env::current_exe().map_err(|_| failed())?,
            self.profile.directory(),
        )
        .map_err(|_| failed())?;
        let native = WindowsToast::new(id).map_err(|_| failed())?;
        *self.native.lock().map_err(|_| failed())? = Some(native);
        Ok(())
    }
    pub fn set(&self, expected: u64, enable: bool) -> Result<DesktopView, UiError> {
        let _serial = self.serial.lock().map_err(|_| failed())?;
        let mut state = self.state.lock().map_err(|_| failed())?;
        if state.revision != expected {
            return Err(error("reminder_changed", "提醒设置已变化，请刷新后再试。"));
        }
        if expected >= MAX_WIRE_INTEGER {
            return Err(failed());
        }
        let mut next = state.clone();
        next.revision += 1;
        next.enabled = enable;
        self.save(&next)?;
        *state = next;
        self.enabled.store(enable, Ordering::Release);
        drop(state);
        if enable {
            let _ = self.configure_native();
        } else {
            if let Some(native) = self.native.lock().map_err(|_| failed())?.take() {
                native.clear();
            }
            self.activation.lock().map_err(|_| failed())?.clear();
        }
        self.snapshot(false)
    }
    pub fn probe(&self) -> Result<DesktopView, UiError> {
        let _serial = self.serial.lock().map_err(|_| failed())?;
        if !self.enabled.load(Ordering::Acquire) {
            return Err(error("reminder_disabled", "请先明确启用提醒。"));
        }
        let missing = self.native.lock().map_err(|_| failed())?.is_none();
        if missing {
            let _ = self.configure_native();
        }
        if let Some(native) = self.native.lock().map_err(|_| failed())?.as_ref() {
            let _ = native.probe_permission();
        }
        self.snapshot(false)
    }
    fn current(&self, row: &Row) -> Result<TaskRecord, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay)
            || row.until_ms <= (self.clock)().utc.timestamp_millis()
        {
            return Err(stale());
        }
        let (id, generation) = row.target.ok_or_else(stale)?;
        let task = self
            .tasks
            .task(id, &UseScope::LongTerm)
            .map_err(|_| stale())?;
        if task.task.assignee != Some(self.profile.identity().owner)
            || task.reminder_generation != generation
            || matches!(task.task.state, TaskState::Completed | TaskState::Cancelled)
        {
            return Err(stale());
        }
        Ok(task)
    }
    fn deliver(&self, row: Row, title: ToastTitle) -> Result<(), UiError> {
        let now = (self.clock)().utc.timestamp_millis();
        {
            let mut state = self.state.lock().map_err(|_| failed())?;
            if state.rows.iter().any(|r| r.key == row.key) {
                return Ok(());
            }
            let mut next = state.clone();
            next.rows.retain(|r| r.until_ms > now);
            if next.rows.len() >= 200 {
                next.omitted = next.omitted.saturating_add(1);
                self.save(&next)?;
                *state = next;
                return Ok(());
            }
            next.rows.push(row.clone());
            self.save(&next)?;
            *state = next;
        }
        let outcome = {
            let native = self.native.lock().map_err(|_| failed())?;
            // Shares the native lock with privacy clearing. A stop ACK cannot
            // precede an old dispatch that had only passed an earlier check.
            if !self.enabled.load(Ordering::Acquire)
                || (row.target.is_some() && self.current(&row).is_err())
            {
                ToastDelivery::Unavailable
            } else {
                native.as_ref().map_or(ToastDelivery::Unavailable, |n| {
                    n.show(row.token, title, row.until_ms)
                })
            }
        };
        let status = match outcome {
            ToastDelivery::AcceptedBySystem => Delivery::AcceptedBySystem,
            ToastDelivery::Disabled(_) => Delivery::Blocked,
            ToastDelivery::Unavailable => Delivery::Unavailable,
        };
        let mut state = self.state.lock().map_err(|_| failed())?;
        let mut next = state.clone();
        if let Some(r) = next.rows.iter_mut().find(|r| r.token == row.token) {
            r.state = status;
        }
        self.save(&next)?;
        *state = next;
        Ok(())
    }
    fn events(&self) -> Result<(), UiError> {
        let events = self
            .native
            .lock()
            .map_err(|_| failed())?
            .as_ref()
            .map(WindowsToast::take_events)
            .unwrap_or_default();
        if events.is_empty() {
            return Ok(());
        }
        let mut state = self.state.lock().map_err(|_| failed())?;
        let mut next = state.clone();
        let mut changed = false;
        for event in events {
            match event {
                ToastEvent::Activated(id) => {
                    if next.rows.iter().any(|r| r.token == id) {
                        let mut queue = self.activation.lock().map_err(|_| failed())?;
                        if queue.len() < 64 && !queue.contains(&id) {
                            queue.push_back(id);
                            if let Ok(callback) = self.foreground.lock()
                                && let Some(callback) = callback.as_ref()
                            {
                                callback();
                            }
                        }
                    }
                }
                ToastEvent::Failed(id) => {
                    if let Some(row) = next.rows.iter_mut().find(|r| r.token == id) {
                        row.state = Delivery::Unknown;
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.save(&next)?;
            *state = next;
        }
        Ok(())
    }
    fn tick(&self) -> Result<(), UiError> {
        let Ok(_serial) = self.serial.try_lock() else {
            return Ok(());
        };
        let Ok(_task_edits) = self.task_edits.try_lock() else {
            return Ok(());
        };
        if !self.enabled.load(Ordering::Acquire) {
            return Ok(());
        }
        self.events()?;
        // Source-free technical failures keep their existing in-app notice.
        // A terminal attempt is published to Windows only once while retained.
        let faults = self.center.lock().map_err(|_| failed())?.snapshot().items;
        for notice in faults
            .into_iter()
            .filter(|n| {
                !n.read && !n.dismissed && matches!(n.state, State::Failed | State::PartialFailure)
            })
            .take(16)
        {
            let key = format!("notice:{}:{}", notice.task, notice.attempt);
            let now = (self.clock)();
            self.deliver(
                Row {
                    token: RunId::new(),
                    key,
                    target: None,
                    scheduled: now.clone(),
                    until_ms: now.utc.timestamp_millis() + 86_400_000,
                    date_only: false,
                    outcome_unknown: false,
                    state: Delivery::Pending,
                    read: false,
                    dismissed: false,
                },
                ToastTitle::NeedsAttention,
            )?;
        }
        if !self.profile.memory_allowed(Stage::QueryDisplay)
            || !self.profile.memory_allowed(Stage::Persist)
        {
            return Ok(());
        }
        let epoch = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?
            .epochs;
        let cursor = *self.cursor.lock().map_err(|_| failed())?;
        let page = self
            .tasks
            .task_queue_page(&UseScope::LongTerm, cursor, 64)
            .map_err(|_| failed())?;
        *self.cursor.lock().map_err(|_| failed())? = page.next;
        for record in page.tasks {
            if record.task.assignee != Some(self.profile.identity().owner) {
                continue;
            }
            let Some(pending) = self
                .service
                .poll(record.task.task_id, &UseScope::LongTerm, &epoch)
                .map_err(|_| failed())?
            else {
                continue;
            };
            // This mandatory gate checks the exact claim immediately before
            // publishing. The serialized title is never sent to Windows.
            self.service
                .serialized_notice(&pending)
                .map_err(|_| failed())?;
            let notice = pending.notice();
            let row = Row {
                token: RunId::new(),
                key: notice.key.clone(),
                target: Some((record.task.task_id, record.reminder_generation)),
                scheduled: notice.scheduled_at.clone(),
                until_ms: (self.clock)().utc.timestamp_millis() + 300_000,
                date_only: notice.date_only,
                outcome_unknown: notice.outcome_unknown,
                state: Delivery::Pending,
                read: false,
                dismissed: false,
            };
            let token = row.token;
            self.deliver(row, ToastTitle::TaskDue)?;
            let accepted = self
                .state
                .lock()
                .map_err(|_| failed())?
                .rows
                .iter()
                .any(|r| r.token == token && matches!(r.state, Delivery::AcceptedBySystem));
            self.service
                .acknowledge(&pending, accepted, &epoch)
                .map_err(|_| failed())?;
        }
        Ok(())
    }
    pub fn snapshot(&self, list: bool) -> Result<DesktopView, UiError> {
        self.events()?;
        let state = self.state.lock().map_err(|_| failed())?.clone();
        let native = self.native.lock().map_err(|_| failed())?;
        let permission = if !state.enabled {
            "not_requested".into()
        } else {
            native
                .as_ref()
                .map(|n| {
                    serde_json::to_value(n.permission())
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .to_owned()
                })
                .unwrap_or_else(|| "unavailable".into())
        };
        let readable = self.profile.memory_allowed(Stage::QueryDisplay);
        let active = state.rows.iter().rev().filter(|r| !r.dismissed);
        let unread = active
            .clone()
            .filter(|r| !r.read && (r.target.is_none() || readable))
            .count() as u32;
        let mut items = vec![];
        if list {
            for row in active {
                if row.target.is_some() && !readable {
                    continue;
                }
                let task = if row.target.is_some() {
                    self.current(row).ok()
                } else {
                    None
                };
                let (title, task_id, action) = if row.target.is_none() {
                    (Some("有工作需要检查".to_owned()), None, "open_settings")
                } else if let Some(task) = task {
                    (
                        Some(task.task.title.clone()),
                        Some(task.task.task_id),
                        "open_task",
                    )
                } else {
                    (None, None, "unavailable")
                };
                let visible = row.target.is_none() || task_id.is_some();
                items.push(SystemReminderItem {
                    token: row.token,
                    state: row.state.label().into(),
                    scheduled_at: visible.then(|| row.scheduled.clone()),
                    date_only: visible && row.date_only,
                    outcome_unknown: visible && row.outcome_unknown,
                    task_id,
                    title,
                    read: row.read,
                    action: action.into(),
                });
            }
        }
        let status = SystemReminderStatus {
            revision: state.revision,
            enabled: state.enabled,
            permission,
            registration_ready: native.is_some(),
            unread,
            omitted: state.omitted,
        };
        drop(native);
        for item in &mut items {
            if item.task_id.is_some()
                && state
                    .rows
                    .iter()
                    .find(|r| r.token == item.token)
                    .is_none_or(|r| self.current(r).is_err())
            {
                item.task_id = None;
                item.title = None;
                item.scheduled_at = None;
                item.date_only = false;
                item.outcome_unknown = false;
                item.action = "unavailable".into();
            }
        }
        Ok(DesktopView::SystemReminders { status, items })
    }
    pub fn take_activation(&self) -> Result<DesktopView, UiError> {
        self.events()?;
        let token = self.activation.lock().map_err(|_| failed())?.pop_front();
        let state = self.state.lock().map_err(|_| failed())?;
        let open_settings = token.is_some_and(|t| {
            state
                .rows
                .iter()
                .any(|r| r.token == t && r.target.is_none())
        });
        Ok(DesktopView::SystemReminderActivation {
            token,
            open_settings,
        })
    }
    pub fn target(&self, token: RunId) -> Result<RevisionRef, UiError> {
        let row = self
            .state
            .lock()
            .map_err(|_| failed())?
            .rows
            .iter()
            .find(|r| r.token == token)
            .cloned()
            .ok_or_else(stale)?;
        let task = self.current(&row)?;
        let mut state = self.state.lock().map_err(|_| failed())?;
        let mut next = state.clone();
        if let Some(row) = next.rows.iter_mut().find(|r| r.token == token) {
            row.read = true;
        }
        self.save(&next)?;
        *state = next;
        Ok(task.task.revision.clone())
    }
    pub fn dismiss(&self, token: RunId) -> Result<DesktopView, UiError> {
        {
            let mut state = self.state.lock().map_err(|_| failed())?;
            let mut next = state.clone();
            let row = next
                .rows
                .iter_mut()
                .find(|r| r.token == token)
                .ok_or_else(stale)?;
            row.dismissed = true;
            row.read = true;
            self.save(&next)?;
            *state = next;
        }
        if let Some(native) = self.native.lock().map_err(|_| failed())?.as_ref() {
            native.remove(token);
        }
        self.snapshot(true)
    }
    pub fn set_foreground(&self, callback: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.foreground.lock() {
            *slot = Some(callback);
        }
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut worker) = self.worker.lock()
            && let Some(worker) = worker.take()
            && worker.thread().id() != std::thread::current().id()
        {
            let _ = worker.join();
        }
    }
    pub fn restrict_sources(&self) {
        let tokens = self
            .state
            .lock()
            .map(|s| {
                s.rows
                    .iter()
                    .filter(|r| r.target.is_some())
                    .map(|r| r.token)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if let Ok(native) = self.native.lock()
            && let Some(native) = native.as_ref()
        {
            for token in tokens {
                native.remove(token);
            }
        }
        if let Ok(mut queue) = self.activation.lock() {
            queue.clear();
        }
    }
}
impl Drop for DesktopReminders {
    fn drop(&mut self) {
        self.stop();
    }
}
