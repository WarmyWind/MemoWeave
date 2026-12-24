//! Remove enrollment copies whose consent text expired, using stored features.
use super::*;

impl IdentityLifecyclePort {
    /// Receipts require both attribution and voice enrollment cleanup to finish.
    pub fn expire_text_if_due(
        &self,
        targets: &[(SourceRef, i64, &[DependentTextImpact])],
        epochs: Epochs,
        due: impl Fn() -> bool,
    ) -> Result<(), IdentityError> {
        let scope = WorkTextExpiryScope::new(targets).map_err(|_| IdentityError::Invalid)?;
        if epochs.validate().is_err() || !self.ready() || !due() {
            return Err(IdentityError::Revoked);
        }
        self.identities.expire_text_if_due(&scope, &epochs, &due)?;
        self.enrollment.expire_consent_if_due(&scope, &epochs, &due)
    }
}

impl EnrollmentStore {
    fn expire_consent_if_due(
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
            "SELECT record_json,blob_json FROM idn_samples
             WHERE (json_extract(record_json,'$.consent_witness.source.device_id')||':'||
                    json_extract(record_json,'$.consent_witness.source.stream_id')||':'||
                    json_extract(record_json,'$.consent_witness.source.sequence')) IN (SELECT value FROM json_each(?1))
             LIMIT 10001", [&keys], |row| Ok((row.get::<_, String>(0)?,row.get::<_, Option<String>>(1)?)),
        )).map_err(failed)?;
        if rows.len() > 10_000 {
            return Err(IdentityError::Pending);
        }
        let mut ids = BTreeSet::new();
        let mut profile_ids = BTreeSet::new();
        let mut pending = Vec::new();
        for (raw, blob) in rows {
            let sample: EnrollmentSample = serde_json::from_str(&raw).map_err(failed)?;
            if scope.affects(&sample.consent_witness) {
                ids.insert(sample.sample_id);
                profile_ids.insert(sample.profile_id);
                if let Some(raw) = blob {
                    let receipt: BlobReceipt = serde_json::from_str(&raw).map_err(failed)?;
                    pending.push((receipt.encrypted_sha256, raw));
                }
            }
        }
        if !ids.is_empty() {
            let mut profiles = Vec::new();
            let mut expired_history = Vec::new();
            let removed = serde_json::to_string(&ids).map_err(failed)?;
            for id in profile_ids {
                let profile = self
                    .voice_profile_after_cleanup(id, &ids, true)?
                    .ok_or(IdentityError::Pending)?;
                profiles.push(profile);
                let key = id.to_string();
                let revisions = self.reader.query(|db| db.query_map(
                    "SELECT number FROM idn_profile_history WHERE profile_id=?1 AND EXISTS (
                        SELECT 1 FROM json_each(profile_json,'$.enrollment_sample_ids')
                        WHERE value IN (SELECT value FROM json_each(?2))) LIMIT 10001", (&key,&removed),
                    |r| r.get::<_,i64>(0),
                )).map_err(failed)?;
                if expired_history.len() + revisions.len() > 10_000 {
                    return Err(IdentityError::Pending);
                }
                expired_history.extend(revisions.into_iter().map(|number| (key.clone(), number)));
            }
            let input = serde_json::to_vec(&(seq, &ids)).map_err(failed)?;
            let hash = format!("{:x}", Sha256::digest(input));
            let spec = CommandSpec {
                idempotency_key: format!("idn:voice-text-expiry:{hash}"),
                input_hash: hash,
                epochs: epochs.clone(),
                compare_and_swap: profiles
                    .iter()
                    .map(|profile| CompareAndSwap {
                        entity_key: format!("profile:{}", profile.profile_id),
                        expected_revision: profile.revision.number - 1,
                    })
                    .collect(),
            };
            self.writer
                .command_at_memory_seq(
                    &spec,
                    seq,
                    || {
                        due().then_some(()).ok_or_else(|| {
                            StorageError::Rejected("voice_text_expiry_changed".into())
                        })
                    },
                    |tx| {
                        for id in &ids {
                            tx.execute(
                                "DELETE FROM idn_samples WHERE sample_id=?1",
                                [id.to_string()],
                            )?;
                        }
                        for (key, number) in &expired_history {
                            tx.execute(
                                "DELETE FROM idn_profile_history WHERE profile_id=?1 AND number=?2",
                                (key, *number),
                            )?;
                        }
                        for profile in &profiles {
                            let key = profile.profile_id.to_string();
                            let raw = serde_json::to_string(profile).map_err(|_| {
                                StorageError::Rejected("voice_text_expiry_encoding".into())
                            })?;
                            tx.execute(
                                "UPDATE idn_profiles SET current_json=?2 WHERE profile_id=?1",
                                (&key, &raw),
                            )?;
                            tx.execute(
                                "INSERT INTO idn_profile_history VALUES(?1,?2,?3)",
                                (&key, profile.revision.number as i64, &raw),
                            )?;
                        }
                        for (sha, raw) in &pending {
                            tx.execute(
                                "INSERT OR IGNORE INTO idn_voice_pending_blobs VALUES(?1,?2)",
                                (sha, raw),
                            )?;
                        }
                        tx.emit(
                            "voice_profile.consent_expired",
                            serde_json::json!({"samples":ids.len(),"profiles":profiles.len()}),
                        )?;
                        Ok(serde_json::json!(true))
                    },
                )
                .map_err(failed)?;
        } else if self.writer.memory_seq().map_err(failed)? != seq {
            return Err(IdentityError::Pending);
        }
        if !due() || self.drain_voice_blobs(epochs)? > 0 || !due() {
            return Err(IdentityError::Pending);
        }
        Ok(())
    }
}
