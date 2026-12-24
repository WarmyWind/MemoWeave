//! Admission stamps are independent of an HWND or a successful older capture.
use crate::*;
use memoweave_domain::{Epochs, RunId};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FramePermit {
    pub session_id: RunId,
    pub generation: u64,
    pub epochs: Epochs,
}
struct State {
    generation: u64,
    active: Option<(WindowSession, Epochs)>,
}
#[derive(Clone)]
pub struct FrameAdmission {
    state: Arc<Mutex<State>>,
}
impl Default for FrameAdmission {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                generation: 1,
                active: None,
            })),
        }
    }
}
impl FrameAdmission {
    pub fn activate(
        &self,
        window: WindowSession,
        epochs: Epochs,
    ) -> Result<FramePermit, ScreenError> {
        window.validate()?;
        use memoweave_domain::Validate;
        epochs.validate().map_err(|_| ScreenError::Invalid)?;
        let mut state = self.state.lock().map_err(|_| ScreenError::Revoked)?;
        state.generation = state
            .generation
            .checked_add(1)
            .filter(|x| *x <= memoweave_domain::MAX_WIRE_INTEGER)
            .ok_or(ScreenError::Invalid)?;
        let permit = FramePermit {
            session_id: window.session_id,
            generation: state.generation,
            epochs: epochs.clone(),
        };
        state.active = Some((window, epochs));
        Ok(permit)
    }
    pub fn stop(&self) -> Result<(), ScreenError> {
        let mut state = self.state.lock().map_err(|_| ScreenError::Revoked)?;
        state.active = None;
        state.generation = state
            .generation
            .checked_add(1)
            .ok_or(ScreenError::Invalid)?;
        Ok(())
    }
    pub fn eligible(&self, permit: &FramePermit) -> bool {
        self.state.lock().is_ok_and(|state| {
            state.generation == permit.generation
                && state.active.as_ref().is_some_and(|(window, epochs)| {
                    window.session_id == permit.session_id && *epochs == permit.epochs
                })
        })
    }
    /// Linearizes copying/admission against stop. Callers repeat admission for
    /// persistence; possession of a cached frame alone is never authority.
    pub fn with_live<T>(
        &self,
        permit: &FramePermit,
        action: impl FnOnce() -> T,
    ) -> Result<T, ScreenError> {
        let state = self.state.lock().map_err(|_| ScreenError::Revoked)?;
        if state.generation != permit.generation
            || state
                .active
                .as_ref()
                .is_none_or(|(w, e)| w.session_id != permit.session_id || *e != permit.epochs)
        {
            return Err(ScreenError::Revoked);
        }
        Ok(action())
    }
}
