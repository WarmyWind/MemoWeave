//! Complete currently readable input closure. Consumers must authorize every
//! returned stored scope/resource before sending any derived text elsewhere.
use super::*;
#[derive(Debug, Clone)]
pub struct SourceEvidenceInput {
    pub reference: EvidenceRef,
    pub stored_scope: UseScope,
}
impl SourceStore {
    pub fn evidence_inputs(
        &self,
        reference: &EvidenceRef,
        scope: &UseScope,
        limit: usize,
    ) -> Result<Vec<SourceEvidenceInput>, IngestionError> {
        if !(1..=1024).contains(&limit) {
            return Err(IngestionError::Invalid);
        }
        // The entry itself must use the exact scope. Only registered child
        // dependencies may narrow long-term input into a temporary output.
        self.resolve(reference, scope)?;
        let mut pending = vec![(reference.clone(), scope.clone())];
        let mut seen = std::collections::BTreeSet::new();
        let mut result = vec![];
        while let Some((reference, parent_scope)) = pending.pop() {
            let stored_scope = self.dependency_scope(&reference.source, &parent_scope)?;
            if !seen.insert(serde_json::to_string(&(&reference, &stored_scope)).map_err(persist)?) {
                continue;
            }
            if result.len() >= limit {
                return Err(IngestionError::Invalid);
            }
            // Preserve resolve()'s immutable historical-reference semantics.
            // Model/export callers separately require current source heads.
            self.resolve(&reference, &stored_scope)?;
            let view = self.historical_view_shared(&reference,&stored_scope)?;
            let artifact = Self::artifact_for(&reference.locator);
            let dependencies = view
                .extensions
                .iter()
                .filter(|e| artifact.as_ref().is_none_or(|a| e.artifact == *a))
                .flat_map(|e| e.dependencies.iter())
                .collect::<Vec<_>>();
            pending.extend(
                dependencies
                    .into_iter()
                    .rev()
                    .map(|e| (e.clone(), stored_scope.clone())),
            );
            result.push(SourceEvidenceInput {
                reference,
                stored_scope,
            });
        }
        // Recheck the entry after traversal; resolve also checks all of its
        // dependencies and rejects a concurrent upstream revision/withdrawal.
        self.resolve(&result[0].reference, scope)?;
        Ok(result)
    }
}
