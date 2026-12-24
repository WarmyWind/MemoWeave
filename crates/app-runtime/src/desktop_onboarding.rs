//! UIW learning progress only: no model, import, capture or policy operations.
use memoweave_desktop::{OnboardingProgress, OnboardingStepState, UiError, error};
use memoweave_domain::MAX_WIRE_INTEGER;
use memoweave_storage::ProtectedDocument;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored { schema_version: u32, progress: OnboardingProgress }
pub(crate) struct OnboardingStore { document: ProtectedDocument, state: Mutex<OnboardingProgress> }
fn unavailable() -> UiError { error("onboarding_unavailable", "使用引导进度暂时无法保存，可先跳过并继续使用应用。") }
fn valid(progress: &OnboardingProgress) -> bool {
    progress.revision > 0 && progress.revision <= MAX_WIRE_INTEGER && progress.step.is_none_or(|n| n < 4)
}
impl OnboardingStore {
    pub fn open(document: ProtectedDocument) -> Result<Self, UiError> {
        let progress = match document.read().map_err(|_| unavailable())? {
            None => OnboardingProgress { revision: 1, step: None, steps: [OnboardingStepState::Pending; 4], dismissed: false },
            Some(bytes) => {
                if bytes.len() > 8192 { return Err(unavailable()); }
                let stored: Stored = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
                if stored.schema_version != 1 || !valid(&stored.progress) { return Err(unavailable()); }
                stored.progress
            }
        };
        Ok(Self { document, state: Mutex::new(progress) })
    }
    pub fn read(&self) -> Result<OnboardingProgress, UiError> {
        Ok(self.state.lock().map_err(|_| unavailable())?.clone())
    }
    pub fn save(&self, expected: u64, step: Option<u8>, steps: [OnboardingStepState; 4], dismissed: bool) -> Result<OnboardingProgress, UiError> {
        let mut state = self.state.lock().map_err(|_| unavailable())?;
        if state.revision != expected { return Err(error("onboarding_changed", "引导进度已变化，请重新打开后继续。")); }
        if expected >= MAX_WIRE_INTEGER { return Err(unavailable()); }
        let next = OnboardingProgress { revision: expected + 1, step, steps, dismissed };
        if !valid(&next) { return Err(error("invalid_arguments", "引导步骤无法识别。")); }
        let bytes = serde_json::to_vec(&Stored { schema_version: 1, progress: next.clone() }).map_err(|_| unavailable())?;
        self.document.write(&bytes).map_err(|_| unavailable())?;
        *state = next.clone();
        Ok(next)
    }
}
