use crate::*;
use memoweave_domain::*;
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TermLookup {
    pub expression: String,
    pub meanings: Vec<ScopedRuleView>,
    pub ambiguous: bool,
}
impl MemoryRepository {
    /// Keep general meanings visible as candidates; never overwrite a project's definition.
    pub fn lookup_term(
        &self,
        expression: &str,
        context: &RuleContext,
        valid_at: TimeMark,
        known_at: TimeMark,
        scope: &UseScope,
    ) -> Result<TermLookup, MemoryError> {
        if expression.trim().is_empty() {
            return Err(MemoryError::Invalid);
        }
        let meanings = self
            .applicable_rules(context, valid_at, known_at, scope)?
            .into_iter()
            .filter(
                |r| matches!(&r.command.value,RuleValue::Term{expression:e,..} if e==expression),
            )
            .collect::<Vec<_>>();
        let highest = meanings.first().map(|r| r.specificity);
        let unique = meanings
            .iter()
            .filter(|r| Some(r.specificity) == highest)
            .filter_map(|r| {
                if let RuleValue::Term { meaning, .. } = &r.command.value {
                    Some(meaning)
                } else {
                    None
                }
            })
            .collect::<std::collections::BTreeSet<_>>();
        Ok(TermLookup {
            expression: expression.into(),
            ambiguous: unique.len() > 1,
            meanings,
        })
    }
}
