//! An explicit producer attempt; late callbacks cannot silently begin a retry.
use crate::*;
use std::sync::{Arc, Mutex};

pub type SharedCenter = Arc<Mutex<Center>>;

struct Progress {
    attempt: u32,
    sequence: u64,
    state: State,
    action: Option<Action>,
}

pub struct Producer {
    center: SharedCenter,
    task: RunId,
    category: Category,
    title: Title,
    detail: Option<String>,
    progress: Mutex<Progress>,
}

impl Producer {
    /// Calling begin is a native decision to start a new attempt. Reusing this
    /// handle after a terminal state never creates a retry or revives old work.
    pub fn begin(
        center: SharedCenter,
        task: RunId,
        category: Category,
        title: Title,
        action: Option<Action>,
    ) -> Result<Arc<Self>, NoticeError> {
        Self::begin_with_detail(center, task, category, title, action, None)
    }

    pub fn begin_with_detail(
        center: SharedCenter,
        task: RunId,
        category: Category,
        title: Title,
        action: Option<Action>,
        detail: Option<&str>,
    ) -> Result<Arc<Self>, NoticeError> {
        let detail = detail.map(|s| s.to_owned());
        let mut owner = center.lock().map_err(|_| NoticeError::Invalid)?;
        let attempt = owner.items.get(&task).map_or(Ok(1), |(_, n)| {
            n.attempt.checked_add(1).ok_or(NoticeError::Invalid)
        })?;
        owner.publish(Notice {
            id: task,
            task,
            attempt,
            sequence: 1,
            category,
            state: State::Queued,
            title,
            completed: None,
            total: None,
            action,
            detail: detail.clone(),
            read: false,
            dismissed: false,
        })?;
        drop(owner);
        Ok(Arc::new(Self {
            center,
            task,
            category,
            title,
            detail,
            progress: Mutex::new(Progress {
                attempt,
                sequence: 1,
                state: State::Queued,
                action,
            }),
        }))
    }

    pub fn report(&self, state: State, action: Option<Action>) -> Result<(), NoticeError> {
        let mut progress = self.progress.lock().map_err(|_| NoticeError::Invalid)?;
        if progress.state.terminal()
            || (progress.state == state && progress.action == action)
            || (progress.state == State::Cancelling && !state.terminal())
            || (progress.state == State::Cancelling && state == State::Completed)
        {
            return Ok(());
        }
        let sequence = progress
            .sequence
            .checked_add(1)
            .ok_or(NoticeError::Invalid)?;
        self.center
            .lock()
            .map_err(|_| NoticeError::Invalid)?
            .publish(Notice {
                id: self.task,
                task: self.task,
                attempt: progress.attempt,
                sequence,
                category: self.category,
                state,
                title: self.title,
                completed: None,
                total: None,
                action,
                detail: self.detail.clone(),
                read: false,
                dismissed: false,
            })?;
        progress.sequence = sequence;
        progress.state = state;
        progress.action = action;
        Ok(())
    }
}
