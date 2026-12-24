//! Content-free, bounded technical notifications; not the business task store.
use memoweave_domain::RunId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod producer;
pub use producer::{Producer, SharedCenter};

#[cfg(windows)]
pub mod windows_toast;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    System,
    Import,
    Transcription,
    Memory,
    Agent,
    Reminder,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Queued,
    Running,
    WaitingInput,
    WaitingApproval,
    Cancelling,
    Completed,
    PartialFailure,
    Failed,
    Cancelled,
}
impl State {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::PartialFailure | Self::Failed | Self::Cancelled
        )
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    OpenSettings,
    OpenImports,
    OpenConversation,
    OpenTasks,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    pub id: RunId,
    /// Producer-owned opaque identity, never a file path or transcript.
    pub task: RunId,
    pub attempt: u32,
    pub sequence: u64,
    pub category: Category,
    pub state: State,
    /// Closed title key, translated in the presentation layer.
    pub title: Title,
    pub completed: Option<u32>,
    pub total: Option<u32>,
    pub action: Option<Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub read: bool,
    pub dismissed: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Title {
    ImportProcessing,
    Transcribing,
    OrganizingMemory,
    AnalyzingImports,
    AgentWorking,
    ModelUnavailable,
    CaptureFailed,
    TaskDue,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub revision: u64,
    pub unread: u32,
    pub omitted: u64,
    pub items: Vec<Notice>,
}
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum NoticeError {
    #[error("invalid_notice")]
    Invalid,
    #[error("notice_not_found")]
    NotFound,
}

pub struct Center {
    capacity: usize,
    revision: u64,
    omitted: u64,
    items: BTreeMap<RunId, (u64, Notice)>,
    remembered_acks: BTreeMap<RunId, (u32, bool, bool)>,
}
impl Center {
    /// Native producer state includes dismissed rows; dismissing UI never
    /// changes whether actual work is running, stopping or acknowledged.
    pub fn state(&self, task: RunId) -> Option<State> {
        self.items.get(&task).map(|(_, n)| n.state)
    }
    pub fn request_stop(&mut self, task: RunId, pending: bool) -> Result<(), NoticeError> {
        let Some((_, old)) = self.items.get(&task) else {
            return Ok(());
        };
        let state = if pending {
            State::Cancelling
        } else {
            State::Cancelled
        };
        if old.state.terminal() || old.state == state {
            return Ok(());
        }
        let mut notice = old.clone();
        notice.sequence = notice.sequence.checked_add(1).ok_or(NoticeError::Invalid)?;
        notice.state = state;
        self.publish(notice)
    }
    /// Closed producer API; internal errors and working content never enter it.
    pub fn update(
        &mut self,
        task: RunId,
        category: Category,
        title: Title,
        state: State,
        action: Option<Action>,
    ) -> Result<(), NoticeError> {
        let old = self.items.get(&task).map(|(_, n)| n);
        let retry = old.is_some_and(|n| n.state.terminal() && !state.terminal());
        let attempt = old.map_or(1, |n| n.attempt + u32::from(retry));
        let sequence = old.map_or(1, |n| if retry { 1 } else { n.sequence + 1 });
        self.publish(Notice {
            id: task,
            task,
            attempt,
            sequence,
            category,
            state,
            title,
            completed: None,
            total: None,
            action,
            detail: None,
            read: false,
            dismissed: false,
        })
    }
    pub fn new(capacity: usize) -> Result<Self, NoticeError> {
        if !(1..=1000).contains(&capacity) {
            return Err(NoticeError::Invalid);
        }
        Ok(Self {
            capacity,
            revision: 0,
            omitted: 0,
            items: BTreeMap::new(),
            remembered_acks: BTreeMap::new(),
        })
    }
    pub fn load_acks(&mut self, acks: BTreeMap<RunId, (u32, bool, bool)>) {
        self.remembered_acks = acks;
        for (_, n) in self.items.values_mut() {
            if let Some(&(ack_attempt, ack_read, ack_dismissed)) = self.remembered_acks.get(&n.id)
                && n.attempt <= ack_attempt
            {
                n.read |= ack_read;
                n.dismissed |= ack_dismissed;
            }
        }
    }
    pub fn export_acks(&self) -> BTreeMap<RunId, (u32, bool, bool)> {
        self.remembered_acks.clone()
    }
    pub fn publish(&mut self, mut notice: Notice) -> Result<(), NoticeError> {
        if notice.sequence == 0
            || notice.attempt == 0
            || notice.sequence > 9_007_199_254_740_991
            || notice
                .completed
                .zip(notice.total)
                .is_some_and(|(a, b)| a > b)
            || notice.completed.is_some() != notice.total.is_some()
        {
            return Err(NoticeError::Invalid);
        }
        if let Some((_, old)) = self.items.get(&notice.task) {
            if notice.id != old.id {
                return Err(NoticeError::Invalid);
            }
            if notice.attempt < old.attempt
                || (notice.attempt == old.attempt
                    && (notice.sequence <= old.sequence || old.state.terminal()))
            {
                return Ok(());
            }
            if notice.attempt == old.attempt {
                notice.dismissed = old.dismissed;
                notice.read = old.read;
            } else {
                notice.dismissed = false;
                notice.read = false;
            }
        } else {
            if let Some(&(ack_attempt, ack_read, ack_dismissed)) =
                self.remembered_acks.get(&notice.id)
                && notice.attempt <= ack_attempt
            {
                notice.read |= ack_read;
                notice.dismissed |= ack_dismissed;
            }
            if self.items.len() == self.capacity {
                // Prefer old read/closed success. Never silently drop an unseen failure.
                let candidate = self
                    .items
                    .iter()
                    .filter(|(_, (_, n))| {
                        n.state.terminal()
                            && (n.read || n.dismissed)
                            && n.state != State::Failed
                            && n.state != State::PartialFailure
                    })
                    .min_by_key(|(_, (revision, _))| *revision)
                    .map(|(id, _)| *id);
                if let Some(id) = candidate {
                    self.items.remove(&id);
                } else {
                    self.omitted = self.omitted.saturating_add(1);
                    self.revision += 1;
                    return Ok(());
                }
            }
        }
        self.revision += 1;
        self.items.insert(notice.task, (self.revision, notice));
        Ok(())
    }
    pub fn acknowledge(&mut self, id: RunId, dismiss: bool) -> Result<(), NoticeError> {
        let (_, n) = self
            .items
            .values_mut()
            .find(|(_, n)| n.id == id)
            .ok_or(NoticeError::NotFound)?;
        if !n.read || (dismiss && !n.dismissed) {
            n.read = true;
            n.dismissed |= dismiss;
            self.revision += 1;
        }
        let attempt = n.attempt;
        let read = n.read;
        let dismissed = n.dismissed;
        self.remembered_acks.insert(id, (attempt, read, dismissed));
        while self.remembered_acks.len() > 2000 {
            if let Some(&first) = self.remembered_acks.keys().next() {
                self.remembered_acks.remove(&first);
            } else {
                break;
            }
        }
        Ok(())
    }
    pub fn dismiss_resolved(&mut self, task: RunId) -> bool {
        let Some((_, n)) = self.items.get_mut(&task) else {
            return false;
        };
        if n.read && n.dismissed {
            return false;
        }
        n.read = true;
        n.dismissed = true;
        self.revision += 1;
        true
    }
    pub fn snapshot(&self) -> Snapshot {
        let mut values: Vec<_> = self.items.values().filter(|(_, n)| !n.dismissed).collect();
        values.sort_by_key(|(revision, _)| std::cmp::Reverse(*revision));
        Snapshot {
            revision: self.revision,
            unread: values.iter().filter(|(_, n)| !n.read).count() as u32,
            omitted: self.omitted,
            items: values.into_iter().map(|(_, n)| n.clone()).collect(),
        }
    }
}
