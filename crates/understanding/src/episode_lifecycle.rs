use super::*;
use memoweave_domain::ports::*;
impl EpisodeStore {
    pub fn lifecycle_ready(&self) -> bool {
        self.sources.capabilities().cleanup
    }
    pub fn lifecycle_inspect(
        &self,
        c: &LifecycleCommand,
    ) -> Result<Vec<LifecycleDependency>, UnderstandingError> {
        let a = self
            .sources
            .lifecycle_affected(&c.targets)
            .map_err(failed)?;
        let rows = self
            .reader
            .query(|db| {
                db.query_map("SELECT record_json FROM und_observations", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(failed)?;
        let mut out = vec![];
        for raw in rows {
            let o: ObservationRecord = decode(&raw)?;
            if a.includes(&o.input.evidence)
                || o.input
                    .topic
                    .as_ref()
                    .is_some_and(|t| t.evidence.iter().any(|r| a.includes(r)))
            {
                out.push(LifecycleDependency {
                    object_id: o.episode_id,
                    revision: None,
                    sources: vec![o.input.evidence.source],
                    canonical_groups: vec![o.canonical_group],
                });
            }
        }
        Ok(out)
    }
    pub(crate) fn lifecycle_clean_checked(
        &self,
        c: &LifecycleCommand,
        gate: &dyn Fn(&LifecycleCommand) -> bool,
    ) -> Result<(), UnderstandingError> {
        if !gate(c) {
            return Err(UnderstandingError::Unavailable);
        }
        self.runs.lock().map_err(failed)?.clear();
        let a = self
            .sources
            .lifecycle_affected(&c.targets)
            .map_err(failed)?;
        let spec = CommandSpec {
            idempotency_key: format!("und:lifecycle-episodes:{}", c.operation_id),
            input_hash: format!("{:x}", Sha256::digest(encoded(c)?)),
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.clean_matching(
            c.operation_id,
            &spec,
            &|e| a.includes(e),
            &|_, _| None,
            &|| gate(c),
        )
    }

    pub(crate) fn clean_matching(
        &self,
        operation: RunId,
        spec: &CommandSpec,
        affected: &dyn Fn(&EvidenceRef) -> bool,
        keep_topic: &dyn Fn(&TopicBinding, &UseScope) -> Option<TopicBinding>,
        live: &dyn Fn() -> bool,
    ) -> Result<(), UnderstandingError> {
        let _edit = self.writes.lock().map_err(failed)?;
        if !live() {
            return Err(UnderstandingError::Unavailable);
        }
        let obs = self
            .reader
            .query(|db| {
                db.query_map("SELECT record_json FROM und_observations", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(failed)?;
        let mut surviving = BTreeMap::new();
        let mut removed = BTreeSet::new();
        let mut modified = BTreeSet::new();
        let mut episodes = BTreeSet::new();
        let mut retained_bindings = Vec::new();
        let mut revised_binding = |topic: &TopicBinding, scope: &UseScope| {
            let topic = keep_topic(topic, scope)?;
            retained_bindings.push((topic.clone(), scope.clone()));
            Some(topic)
        };
        for raw in obs {
            let mut o: ObservationRecord = decode(&raw)?;
            if affected(&o.input.evidence) {
                episodes.insert(o.episode_id);
                removed.insert(o.key.clone());
                continue;
            }
            if let Some(topic) = &o.input.topic
                && topic.evidence.iter().any(affected)
            {
                o.input.topic = revised_binding(topic, &o.input.use_scope);
                o.fingerprint = o.input.fingerprint();
                episodes.insert(o.episode_id);
                modified.insert(o.key.clone());
            }
            surviving.insert(o.key.clone(), o);
        }
        let threads = self
            .reader
            .query(|db| {
                db.query_map("SELECT record_json FROM und_threads", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(failed)?;
        let mut thread_updates = vec![];
        let mut drop_threads = BTreeSet::new();
        let mut binding_changes = BTreeSet::new();
        for raw in threads {
            let mut t: ThreadRecord = decode(&raw)?;
            if let Some(topic) = &t.binding
                && topic.evidence.iter().any(affected)
            {
                episodes.extend(t.thread.episodes.iter().copied());
                binding_changes.insert(t.thread.id);
                t.binding = revised_binding(topic, &t.use_scope);
                if t.binding.is_none() {
                    drop_threads.insert(t.thread.id);
                    continue;
                }
            }
            thread_updates.push(t);
        }
        if !binding_changes.is_empty() {
            let bindings = encoded(&binding_changes)?;
            let rows = self.reader.query(|db| db.query_map(
                "SELECT DISTINCT episode_id FROM und_thread_episodes WHERE thread_id IN (SELECT value FROM json_each(?1))",
                [&bindings], |r| r.get::<_, String>(0),
            )).map_err(failed)?;
            for id in rows {
                episodes.insert(serde_json::from_value(json!(id)).map_err(failed)?);
            }
        }
        let ep_rows = self
            .reader
            .query(|db| {
                db.query_map("SELECT record_json FROM und_episodes", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(failed)?;
        let mut ep_updates = vec![];
        let mut drop_episodes = BTreeSet::new();
        for raw in ep_rows {
            let mut e: EpisodeRecord = decode(&raw)?;
            if !episodes.contains(&e.episode.id) {
                continue;
            }
            let members = e
                .observation_keys
                .iter()
                .filter_map(|k| surviving.get(k).cloned())
                .collect::<Vec<_>>();
            if members.is_empty() {
                drop_episodes.insert(e.episode.id);
                continue;
            }
            e.observation_keys = members.iter().map(|m| m.key.clone()).collect();
            e.episode.thread_ids.retain(|id| !drop_threads.contains(id));
            if e.episode.thread_ids.is_empty()
                || members.iter().all(|m| m.input.strong_topic_key().is_none())
            {
                e.topic_key = None;
            }
            rebuild_episode(&mut e, &members);
            ep_updates.push(e);
        }
        thread_updates.retain_mut(|t| {
            let before = t.thread.episodes.len();
            t.thread.episodes.retain(|id| !drop_episodes.contains(id));
            binding_changes.contains(&t.thread.id) || before != t.thread.episodes.len()
        });
        let history = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT observation_key,revision,record_json FROM und_observation_history",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
            })
            .map_err(failed)?;
        let mut history_drop = vec![];
        let mut history_update = vec![];
        for (key, rev, raw) in history {
            let mut o: ObservationRecord = decode(&raw)?;
            if affected(&o.input.evidence) {
                episodes.insert(o.episode_id);
                history_drop.push((key, rev));
            } else if let Some(topic) = &o.input.topic
                && topic.evidence.iter().any(affected)
            {
                episodes.insert(o.episode_id);
                o.input.topic = revised_binding(topic, &o.input.use_scope);
                o.fingerprint = o.input.fingerprint();
                history_update.push((key, rev, encoded(&o)?));
            }
        }
        if episodes.is_empty() && binding_changes.is_empty() {
            return Ok(());
        }
        let can_write = || {
            live()
                && retained_bindings.iter().all(|(topic, scope)| {
                    verify_topic(topic, scope, &self.sources).is_ok()
                        && crate::lifecycle::references_allowed(
                            &self.reader,
                            &topic.evidence.iter().collect::<Vec<_>>(),
                        )
                })
        };
        self.writer.command(spec,||if can_write() { Ok(()) } else { Err(StorageError::Rejected("understanding_lifecycle_revoked".into())) },|tx|{
   for key in &removed {tx.execute("DELETE FROM und_observations WHERE observation_key=?1",[key])?;}
   for key in &modified {let o=&surviving[key];tx.execute("UPDATE und_observations SET record_json=?1,fingerprint=?2 WHERE observation_key=?3",[encoded(o).unwrap(),o.fingerprint.clone(),key.clone()])?;}
   for (key,revision) in &history_drop {tx.execute("DELETE FROM und_observation_history WHERE observation_key=?1 AND revision=?2",rusqlite::params![key,revision])?;}
   for (key,revision,raw) in &history_update {tx.execute("UPDATE und_observation_history SET record_json=?1 WHERE observation_key=?2 AND revision=?3",rusqlite::params![raw,key,revision])?;}
   for id in &episodes {tx.execute("DELETE FROM und_summaries WHERE episode_id=?1",[id.to_string()])?;tx.execute("DELETE FROM und_summary_history WHERE episode_id=?1",[id.to_string()])?;}
   for id in &drop_episodes {tx.execute("DELETE FROM und_episodes WHERE episode_id=?1",[id.to_string()])?;tx.execute("DELETE FROM und_thread_episodes WHERE episode_id=?1",[id.to_string()])?;}
   for e in &ep_updates {save_episode(tx,e)?;}
   for t in &thread_updates {tx.execute("UPDATE und_threads SET record_json=?1 WHERE thread_id=?2",[encoded(t).unwrap(),t.thread.id.to_string()])?;}
   for id in &drop_threads {tx.execute("DELETE FROM und_threads WHERE thread_id=?1",[id.to_string()])?;tx.execute("DELETE FROM und_thread_episodes WHERE thread_id=?1",[id.to_string()])?;}
   // Group undo contains old episode snapshots. Remove affected snapshots,
   // preserving independent group edits on other episodes.
   for id in &episodes {tx.execute("DELETE FROM und_group_history WHERE instr(record_json,?1)>0",[id.to_string()])?;}
   tx.emit("work.lifecycle.cleaned",json!({"operation_id":operation,"observations":removed.len(),"episodes":episodes.len()}))?;Ok(json!(true))
  }).map_err(failed)?;
        Ok(())
    }

    pub(crate) fn discard_matching_runs(
        &self,
        affected: &dyn Fn(&EvidenceRef) -> bool,
    ) -> Result<(), UnderstandingError> {
        self.runs.lock().map_err(failed)?.retain(|_, run| {
            !run.observations.values().any(|row| {
                affected(&row.input.evidence)
                    || row
                        .input
                        .topic
                        .as_ref()
                        .is_some_and(|t| t.evidence.iter().any(affected))
            }) && !run.threads.values().any(|row| {
                row.binding
                    .as_ref()
                    .is_some_and(|t| t.evidence.iter().any(affected))
            }) && !run
                .summary_history
                .values()
                .any(|row| row.dependencies.iter().any(affected))
        });
        Ok(())
    }
    pub(crate) fn portable_drafts(
        &self,
        c: &LifecycleCommand,
    ) -> Result<Vec<crate::lifecycle::PortableDraft>, UnderstandingError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT record_json FROM und_episodes ORDER BY episode_id LIMIT 10001",
                    [],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(failed)?;
        if rows.len() > 10000 {
            return Err(UnderstandingError::Unavailable);
        }
        let mut drafts = Vec::new();
        for raw in rows {
            let record: EpisodeRecord = decode(&raw)?;
            if record.use_scope != UseScope::LongTerm {
                return Err(UnderstandingError::Persistence);
            }
            let mut observations = Vec::new();
            let mut dependencies = Vec::new();
            let mut live = true;
            for key in &record.observation_keys {
                let o = self
                    .observation_raw(key, &UseScope::LongTerm)?
                    .ok_or(UnderstandingError::Persistence)?;
                let mut input = o.input.clone();
                input.processing_epochs = c.scope.epochs.clone();
                if !self.live(&input) {
                    live = false;
                    break;
                }
                dependencies.push(o.input.evidence.clone());
                if let Some(t) = &o.input.topic {
                    dependencies.extend(t.evidence.iter().cloned());
                }
                observations.push(o);
            }
            if !live || observations.is_empty() {
                continue;
            }
            let mut threads = Vec::new();
            let mut related = record.episode.thread_ids.clone();
            for id in &record.episode.thread_ids {
                match self.thread(*id, &UseScope::LongTerm) {
                    Ok(t) => {
                        if let Some(binding) = &t.binding {
                            dependencies.extend(binding.evidence.iter().cloned());
                        }
                        related.extend(t.thread.project);
                        related.extend(t.thread.object_ids.iter().copied());
                        threads.push(t);
                    }
                    Err(UnderstandingError::Unavailable) => {
                        live = false;
                        break;
                    }
                    Err(e) => return Err(e),
                }
            }
            if !live {
                continue;
            }
            let view = self.episode(record.episode.id, &UseScope::LongTerm)?;
            if let Some(summary) = &view.summary {
                dependencies.extend(summary.dependencies.iter().cloned());
            }
            drafts.push(crate::lifecycle::PortableDraft {
                id: record.episode.id, kind: PortableKind::Episode, dependencies, related,
                body: serde_json::json!({"schema_version":1,"projection":"current_episode","record":record,"observations":observations,"threads":threads,"summary":view.summary,"restored_execution_authority":false}),
            });
        }
        Ok(drafts)
    }
}
