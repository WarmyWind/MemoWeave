//! Reassess stored identity feedback after exact text witnesses expire.
use super::*;

#[derive(Default)]
struct PrunedHistory {
    revisions: Vec<(String, u64)>,
    retained_proofs: Vec<(String, IdentityRecord)>,
    heads: Vec<(String, IdentityRecord)>,
}

impl IdentityStore {
    fn rejection_from_proof(
        &self,
        record: &IdentityRecord,
        previous_person: Option<PersonRef>,
    ) -> Option<PersonRef> {
        let proof = self.proof_text(
            record.confirmation.as_ref()?,
            &record.use_scope,
            record.confirmation_sha256.as_deref()?,
        )?;
        let intent: IdentityCorrectionIntent = serde_json::from_str(&proof).ok()?;
        if intent.cluster != record.decision.cluster
            || intent.segment.source != record.segment.source
            || intent.segment.locator != record.segment.locator
            || intent.use_scope != record.use_scope
        {
            return None;
        }
        match intent.action {
            IdentityCorrectionAction::Reject { person } => Some(person),
            IdentityCorrectionAction::Assign { person } => {
                previous_person.filter(|old| *old != person)
            }
            IdentityCorrectionAction::Clear => None,
        }
    }

    pub(crate) fn expire_text_if_due(
        &self,
        scope: &WorkTextExpiryScope<'_>,
        epochs: &Epochs,
        due: &dyn Fn() -> bool,
    ) -> Result<(), IdentityError> {
        let _lock = self.writes.lock().map_err(failed)?;
        if !due() {
            return Err(IdentityError::Revoked);
        }
        let seq = self.writer.memory_seq().map_err(failed)?;
        let sources = scope
            .sources()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        let keys = serde_json::to_string(&sources).map_err(failed)?;
        let rows = self.reader.query(|db| db.query_map(
            "SELECT v.segment_key,v.record_json,v.number=h.number
             FROM idn_identity_history v JOIN idn_identity_heads h ON v.segment_key=h.segment_key
             WHERE v.segment_key IN (
                SELECT segment_key FROM idn_identity_history
                WHERE (json_extract(record_json,'$.confirmation.source.device_id')||':'||
                       json_extract(record_json,'$.confirmation.source.stream_id')||':'||
                       json_extract(record_json,'$.confirmation.source.sequence')) IN (SELECT value FROM json_each(?1))
             ) ORDER BY v.segment_key,v.number LIMIT 10001", [&keys],
            |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,bool>(2)?)),
        )).map_err(failed)?;
        if rows.len() > 10_000 {
            return Err(IdentityError::Pending);
        }
        let mut plan = PrunedHistory::default();
        let mut segment = String::new();
        let mut supported = Vec::new();
        let mut previous_person = None;
        let mut affected = false;
        for (key, raw, head) in rows {
            if segment != key {
                segment.clone_from(&key);
                supported.clear();
                previous_person = None;
                affected = false;
            }
            let mut record: IdentityRecord = serde_json::from_str(&raw).map_err(failed)?;
            let expired = record
                .confirmation
                .as_ref()
                .is_some_and(|e| scope.affects(e));
            affected |= expired;
            if !affected {
                supported.clone_from(&record.rejected_people);
            } else {
                supported.retain(|person| record.rejected_people.contains(person));
                if !expired
                    && let Some(person) = self.rejection_from_proof(&record, previous_person)
                    && record.rejected_people.contains(&person)
                    && !supported.contains(&person)
                {
                    supported.push(person);
                }
                let kept = record
                    .rejected_people
                    .iter()
                    .copied()
                    .filter(|person| supported.contains(person))
                    .collect::<Vec<_>>();
                if expired || kept != record.rejected_people {
                    record.rejected_people = kept;
                    if head {
                        let replacement = if expired {
                            let mut replacement = reset_identity(&record, epochs)?;
                            replacement
                                .rejected_people
                                .clone_from(&record.rejected_people);
                            replacement
                        } else {
                            advance_identity(&record, epochs)?
                        };
                        plan.heads.push((key.clone(), replacement));
                    }
                    if expired {
                        plan.revisions.push((key, record.revision.number));
                    } else {
                        // Retain the later explicit proof so a future expiry
                        // can also find the feedback that it still supports.
                        plan.retained_proofs.push((key, record.clone()));
                    }
                }
            }
            previous_person = if expired {
                None
            } else {
                record.decision.person
            };
        }
        if plan.revisions.is_empty() {
            return (due() && self.writer.memory_seq().map_err(failed)? == seq)
                .then_some(())
                .ok_or(IdentityError::Pending);
        }
        let hash = digest(&(seq, &plan.revisions))?;
        let spec = CommandSpec {
            idempotency_key: format!("idn:identity-text-expiry:{hash}"),
            input_hash: hash,
            epochs: epochs.clone(),
            compare_and_swap: plan
                .heads
                .iter()
                .map(|(key, record)| CompareAndSwap {
                    entity_key: format!("identity:{key}"),
                    expected_revision: record.revision.number - 1,
                })
                .collect(),
        };
        self.writer.command_at_memory_seq(&spec, seq,
            || due().then_some(()).ok_or_else(|| StorageError::Rejected("identity_text_expiry_changed".into())),
            |tx| {
                for (key, number) in &plan.revisions {
                    tx.execute("DELETE FROM idn_identity_history WHERE segment_key=?1 AND number=?2", (key,*number as i64))?;
                }
                for (key, record) in &plan.retained_proofs {
                    let raw = serde_json::to_string(record).map_err(|_| StorageError::Rejected("identity_text_expiry_encoding".into()))?;
                    tx.execute("UPDATE idn_identity_history SET record_json=?3 WHERE segment_key=?1 AND number=?2", (key,record.revision.number as i64,&raw))?;
                }
                for (key, record) in &plan.heads {
                    let raw = serde_json::to_string(record).map_err(|_| StorageError::Rejected("identity_text_expiry_encoding".into()))?;
                    let number = record.revision.number as i64;
                    tx.execute("UPDATE idn_identity_heads SET record_json=?2,number=?3 WHERE segment_key=?1", (key,&raw,number))?;
                    tx.execute("INSERT INTO idn_identity_history VALUES(?1,?2,?3)", (key,number,&raw))?;
                }
                tx.emit("identity.feedback.expired", serde_json::json!({"revisions": plan.revisions.len(),"new_heads": plan.heads.len()}))?;
                Ok(serde_json::json!(true))
            },
        ).map_err(failed)?;
        Ok(())
    }
}
