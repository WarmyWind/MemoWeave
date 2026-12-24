//! Text-only expiry retires bound runs and their managed metadata.
use super::*;

impl ExecutionLifecyclePort {
    /// The Root owns the exact text impact and checks the retention deadline.
    pub fn expire_text_if_due(
        &self,
        epochs: Epochs,
        affected: impl Fn(&SourceRef, Option<&RevisionRef>, Option<&EvidenceLocator>) -> bool,
        due: impl Fn() -> bool,
    ) -> Result<(), ExecutionError> {
        if epochs.validate().is_err() {
            return Err(ExecutionError::Invalid);
        }
        let _serial = self
            .serial
            .lock()
            .map_err(|_| ExecutionError::Persistence)?;
        if !self.ready() || !due() {
            return Err(ExecutionError::Stale);
        }
        let runtime = &self.runtime;
        let hit = |row: &RunRow| {
            row.answers
                .iter()
                .any(|source| affected(source, None, None))
                || match &row.dependencies {
                    Some(dependencies) => dependencies
                        .iter()
                        .any(|d| affected(&d.source, Some(&d.revision), d.locator.as_ref())),
                    None => row
                        .source_refs
                        .iter()
                        .any(|source| affected(source, None, None)),
                }
        };
        let guard = || {
            due()
                .then_some(())
                .ok_or_else(|| StorageError::Rejected("execution_text_expiry_changed".into()))
        };
        let (ids, hash) = {
            let _edit = runtime
                .edits
                .lock()
                .map_err(|_| ExecutionError::Persistence)?;
            let ids = self
                .rows()?
                .into_iter()
                .filter_map(|(id, row)| hit(&row).then_some(id))
                .collect::<Vec<_>>();
            if ids.is_empty() {
                return due().then_some(()).ok_or(ExecutionError::Stale);
            }
            let hash = digest(&ids)?;
            let spec = CommandSpec {
                idempotency_key: format!("exe:text-expiry:retire:{hash}"),
                input_hash: hash.clone(),
                epochs: epochs.clone(),
                compare_and_swap: vec![],
            };
            runtime
                .writer
                .command(&spec, guard, |tx| {
                    for id in &ids {
                        tx.execute(
                            "INSERT OR IGNORE INTO exe_retired_runs VALUES(?1)",
                            [id.to_string()],
                        )?;
                    }
                    Ok(json!(true))
                })
                .map_err(|_| ExecutionError::Persistence)?;
            runtime
                .retired_runs
                .write()
                .map_err(|_| ExecutionError::Persistence)?
                .extend(ids.iter().copied());
            (ids, hash)
        };
        if self.stop_retired(&ids)? > 0 {
            return Err(ExecutionError::Unavailable);
        }
        self.artifacts.erase_runs(
            &ids,
            &CommandSpec {
                idempotency_key: format!("exe:text-expiry:artifacts:{hash}"),
                input_hash: hash.clone(),
                epochs: epochs.clone(),
                compare_and_swap: vec![],
            },
            None,
            &due,
        )?;
        runtime
            .writer
            .command(
                &CommandSpec {
                    idempotency_key: format!("exe:text-expiry:runs:{hash}"),
                    input_hash: hash,
                    epochs,
                    compare_and_swap: vec![],
                },
                guard,
                |tx| {
                    for id in &ids {
                        tx.execute("DELETE FROM exe_runs WHERE run_id=?1", [id.to_string()])?;
                    }
                    Ok(json!(true))
                },
            )
            .map_err(|_| ExecutionError::Persistence)?;

        self.forget_retired(&ids)?;

        let _edit = runtime
            .edits
            .lock()
            .map_err(|_| ExecutionError::Persistence)?;
        if !due() || self.rows()?.values().any(hit) {
            return Err(ExecutionError::Stale);
        }
        Ok(())
    }
}
