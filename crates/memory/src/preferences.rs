use crate::*;
use memoweave_domain::*;
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncidentalFeedback {
    Viewed,
    AdoptedOnce,
    RejectedOnce,
    Silence,
    RepeatedClick,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NonLearningReceipt {
    pub persisted: bool,
    pub reason: String,
}
impl MemoryRepository {
    /// Deliberately no write. A later explicit user confirmation is a new command.
    pub fn observe_incidental_feedback(&self, _feedback: IncidentalFeedback) -> NonLearningReceipt {
        NonLearningReceipt {
            persisted: false,
            reason: "explicit_scoped_future_intent_required".into(),
        }
    }
    pub fn applicable_preferences(
        &self,
        context: &RuleContext,
        valid_at: TimeMark,
        known_at: TimeMark,
        scope: &UseScope,
    ) -> Result<Vec<ScopedRuleView>, MemoryError> {
        Ok(self
            .applicable_rules(context, valid_at, known_at, scope)?
            .into_iter()
            .filter(|r| matches!(r.command.value, RuleValue::Preference { .. }))
            .collect())
    }
}
