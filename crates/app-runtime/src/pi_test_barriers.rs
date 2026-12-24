//! Test binary only: hold real native results before delivery/commit.
//! No runtime CLI, IPC or model-accessible fault switch is provided.
use std::sync::{Arc, Mutex};
pub(crate) type Observer = Arc<dyn Fn(&str, usize) + Send + Sync>;
#[derive(Default)]
pub(crate) struct ToolBarriers(Mutex<Option<Observer>>);
impl ToolBarriers {
    pub(crate) fn set(&self, observer: Option<Observer>) {
        *self.0.lock().unwrap() = observer;
    }
    pub(crate) fn reached(&self, phase: &str, observed_units: usize) {
        let observer = self.0.lock().unwrap().clone();
        if let Some(observer) = observer {
            observer(phase, observed_units);
        }
    }
}
