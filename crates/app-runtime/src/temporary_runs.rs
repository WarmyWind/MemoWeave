//! Root-owned R1 source scopes. Only registered real owners may be used by a
//! run; expiry/cancel restricts first, waits for owned work, then erases RAM.
use crate::{profile::LocalProfile, work_registry::RootWorkRegistry};
use memoweave_domain::*;
use memoweave_ingestion::{SourceRecord, SourceStore, canonical_links::CanonicalLinks};
use memoweave_lifecycle::{LifecycleError, retention::RetentionClock, temporary_scope::*};
use memoweave_policy::{Stage, UseScope};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::Duration,
};
struct SourceProof {
    run: RunId,
    digest: String,
}
type SourceProofs = Arc<Mutex<BTreeMap<String, SourceProof>>>;
pub(crate) type RetrievalCleanup = Arc<dyn Fn(RunId) -> bool + Send + Sync>;
pub(crate) struct DerivedCleanup {pub und:RetrievalCleanup,pub proofs:RetrievalCleanup}
struct Owner {
    id: &'static str,
    erase: Box<dyn Fn(RunId) -> bool + Send + Sync>,
}
impl TemporaryParticipant for Owner {
    fn module_id(&self) -> &'static str {
        self.id
    }
    fn end_run(&self, run: RunId) -> Result<bool, LifecycleError> {
        Ok((self.erase)(run))
    }
}
pub(crate) fn source_proof_digest(record: &SourceRecord) -> Option<String> {
    let mut value = serde_json::to_value(record).ok()?;
    let object = value.as_object_mut()?;
    for key in ["revision", "availability", "processing", "lifecycle"] {
        object.remove(key);
    }
    Some(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).ok()?)
    ))
}
fn close(
    registry: &TemporaryScopeRegistry,
    works: &RootWorkRegistry,
    run: RunId,
) -> Result<TemporaryReceipt, LifecycleError> {
    registry.invalidate(run)?;
    works
        .close_run_and_wait(run, Duration::from_millis(500))
        .map_err(|_| LifecycleError::Stale)?;
    registry.close(run)
}
pub(crate) struct TemporaryRuns {
    registry: Arc<TemporaryScopeRegistry>,
    works: Arc<RootWorkRegistry>,
    profile: Arc<LocalProfile>,
    proofs: SourceProofs,
    stop: Arc<(Mutex<bool>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
    retrieval_ready: bool,
    derived_ready:bool,
}
impl TemporaryRuns {
    pub fn new_with_derived(profile:Arc<LocalProfile>,sources:Arc<SourceStore>,canonical:Arc<CanonicalLinks>,works:Arc<RootWorkRegistry>,retrieval:Option<RetrievalCleanup>,derived:DerivedCleanup)->Result<Arc<Self>,LifecycleError>{
        Self::with_clock_and_derived(profile,sources,canonical,works,Arc::new(||chrono::Utc::now().timestamp_millis()),retrieval,Some(derived))
    }
    #[cfg(test)]
    fn with_clock(
        profile: Arc<LocalProfile>,
        sources: Arc<SourceStore>,
        canonical: Arc<CanonicalLinks>,
        works: Arc<RootWorkRegistry>,
        clock: RetentionClock,
        retrieval: Option<RetrievalCleanup>,
    ) -> Result<Arc<Self>, LifecycleError> {
        Self::with_clock_and_derived(profile,sources,canonical,works,clock,retrieval,None)
    }
    fn with_clock_and_derived(profile:Arc<LocalProfile>,sources:Arc<SourceStore>,canonical:Arc<CanonicalLinks>,works:Arc<RootWorkRegistry>,clock:RetentionClock,retrieval:Option<RetrievalCleanup>,derived:Option<DerivedCleanup>)->Result<Arc<Self>,LifecycleError>{
        let proofs: SourceProofs = Arc::new(Mutex::new(BTreeMap::new()));
        let erase = proofs.clone();
        let cancel = works.clone();
        let retrieval_ready = retrieval.is_some();
        let derived_ready=derived.is_some();
        let proof_cleanup=derived.as_ref().map(|d|d.proofs.clone());
        let mut owners: Vec<Arc<dyn TemporaryParticipant>> = vec![
            Arc::new(Owner {
                id: "ING",
                erase: Box::new(move |run| {
                    let Ok(mut rows) = erase.lock() else {
                        return false;
                    };
                    rows.retain(|_, p| p.run != run);
                    drop(rows);
                    canonical.end_run(run).is_ok() && sources.end_run(run).is_ok()
                }),
            }),
            Arc::new(Owner {
                id: "OPS",
                erase: Box::new(move |run| {
                    cancel
                        .close_run_and_wait(run, Duration::from_millis(500))
                        .is_ok()
                        &&proof_cleanup.as_ref().is_none_or(|f|f(run))
                }),
            }),
        ];
        if let Some(derived)=derived {owners.push(Arc::new(Owner {id:"UND",erase:Box::new(move|run|(derived.und)(run))}));}
        if let Some(retrieval) = retrieval {
            owners.push(Arc::new(Owner {
                id: "RET",
                erase: Box::new(move |run| retrieval(run)),
            }));
        }
        let registry = Arc::new(TemporaryScopeRegistry::new(
            profile
                .storage()
                .module_writer("LIF")
                .map_err(|_| LifecycleError::Persistence)?,
            profile.storage().read_view(),
            BootId::new(),
            profile
                .policy()
                .cache_stamp()
                .map_err(|_| LifecycleError::Persistence)?
                .epochs,
            clock,
            owners,
        )?);
        // A fresh boot denies old runs before any new producer is admitted. Empty
        // local owners still run their real cleanup; no old permission is restored.
        for run in registry.pending_cleanup()? {
            let _ = close(&registry, &works, run);
        }
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = stop.clone();
        let sweep = registry.clone();
        let owned = works.clone();
        let worker = std::thread::Builder::new()
            .name("temporary-run-expiry".into())
            .spawn(move || {
                loop {
                    let Ok(stopped) = signal.0.lock() else {
                        break;
                    };
                    if *stopped {
                        break;
                    }
                    let Ok((stopped, _)) =
                        signal.1.wait_timeout(stopped, Duration::from_millis(500))
                    else {
                        break;
                    };
                    if *stopped {
                        break;
                    }
                    drop(stopped);
                    if let Ok(runs) = sweep.pending_cleanup() {
                        for run in runs {
                            let _ = close(&sweep, &owned, run);
                        }
                    }
                }
            })
            .map_err(|_| LifecycleError::Persistence)?;
        Ok(Arc::new(Self {
            registry,
            works,
            profile,
            proofs,
            stop,
            worker: Mutex::new(Some(worker)),
            retrieval_ready,
            derived_ready,
        }))
    }
    pub fn open(&self) -> Result<RunId, LifecycleError> {
        let mut owners=vec!["ING".into(),"OPS".into()];if self.derived_ready{owners.push("UND".into());}
        self.registry.open(owners, &|| {
            self.profile.policy().cache_stamp().is_ok()
        })
    }
    pub fn allows(&self, run: RunId) -> bool {
        self.registry.allows(run)
    }
    pub fn open_question(&self) -> Result<RunId, LifecycleError> {
        if !self.retrieval_ready {
            return Err(LifecycleError::NotAuthorized);
        }
        let mut owners=vec!["ING".into(),"RET".into(),"OPS".into()];if self.derived_ready{owners.push("UND".into());}
        self.registry
            .open(owners, &|| {
                self.profile.policy().cache_stamp().is_ok()
            })
    }
    pub fn invalidate(&self, run: RunId) -> Result<(), LifecycleError> {
        self.registry.invalidate(run)
    }
    pub fn admit_source(&self, record: &SourceRecord) -> Result<(), LifecycleError> {
        let UseScope::RunOnly { run_id } = record.use_scope else {
            return Err(LifecycleError::Invalid);
        };
        if !self.allows(run_id) || record.purpose != memoweave_ingestion::ImportPurpose::ThisRun {
            return Err(LifecycleError::NotAuthorized);
        }
        let policy = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| LifecycleError::Persistence)?;
        if policy.epochs != record.epochs {
            return Err(LifecycleError::Stale);
        }
        let digest = source_proof_digest(record).ok_or(LifecycleError::Invalid)?;
        let mut proofs = self
            .proofs
            .lock()
            .map_err(|_| LifecycleError::Persistence)?;
        if proofs.len() >= 512 {
            return Err(LifecycleError::Invalid);
        }
        let key = record.source.idempotency_key();
        if proofs.contains_key(&key) {
            return Err(LifecycleError::Stale);
        }
        proofs.insert(
            key,
            SourceProof {
                run: run_id,
                digest,
            },
        );
        Ok(())
    }
    pub fn permits_source(&self, record: &SourceRecord, stage: Stage) -> bool {
        if !matches!(stage, Stage::Persist | Stage::Parse | Stage::QueryDisplay) {
            return false;
        }
        let UseScope::RunOnly { run_id } = record.use_scope else {
            return false;
        };
        if !self.allows(run_id) {
            return false;
        }
        let Some(hash) = source_proof_digest(record) else {
            return false;
        };
        self.proofs.lock().is_ok_and(|rows| {
            rows.get(&record.source.idempotency_key())
                .is_some_and(|p| p.run == run_id && p.digest == hash)
        })
    }
    pub fn close(&self, run: RunId) -> Result<TemporaryReceipt, LifecycleError> {
        close(&self.registry, &self.works, run)
    }
}
impl Drop for TemporaryRuns {
    fn drop(&mut self) {
        if let Ok(mut stop) = self.stop.0.lock() {
            *stop = true;
            self.stop.1.notify_all();
        }
        if let Ok(mut worker) = self.worker.lock()
            && let Some(worker) = worker.take()
        {
            let _ = worker.join();
        }
        if let Ok(runs) = self.registry.open_runs() {
            for run in runs {
                let _ = close(&self.registry, &self.works, run);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_fixture;
    use std::sync::{
        Weak,
        atomic::{AtomicI64, Ordering},
    };
    #[test]
    fn actual_r1_source_gate_expiry_and_owner_drop_erase_ram_without_a_content_database_write() {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        let slot: Arc<Mutex<Option<Weak<TemporaryRuns>>>> = Arc::new(Mutex::new(None));
        let access = slot.clone();
        let db = profile.storage();
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(profile.blobs().unwrap()),
            Arc::new(move |r, s| {
                access
                    .lock()
                    .ok()
                    .and_then(|x| x.as_ref().and_then(Weak::upgrade))
                    .is_some_and(|t| t.permits_source(r, s))
            }),
        ));
        let canonical = Arc::new(CanonicalLinks::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            sources.clone(),
            memoweave_ingestion::duplicates::DuplicateDetector::new(
                sources.clone(),
                Arc::new(|_| false),
            ),
            Arc::new(|_| false),
        ));
        let clock = Arc::new(AtomicI64::new(chrono::Utc::now().timestamp_millis()));
        let time = clock.clone();
        let temporary = TemporaryRuns::with_clock(
            profile.clone(),
            sources.clone(),
            canonical,
            RootWorkRegistry::new(8).unwrap(),
            Arc::new(move || time.load(Ordering::Acquire)),
            None,
        )
        .unwrap();
        *slot.lock().unwrap() = Some(Arc::downgrade(&temporary));
        let run = temporary.open().unwrap();
        let before = db.memory_seq().unwrap();
        let e = source_fixture::source_with_record_hook(
            &sources,
            "Authored private R1 canary",
            12,
            UseScope::RunOnly { run_id: run },
            |r| temporary.admit_source(r).unwrap(),
        );
        use memoweave_ingestion::EvidenceResolver;
        assert!(
            sources
                .resolve(&e, &UseScope::RunOnly { run_id: run })
                .is_ok()
        );
        assert!(sources.resolve(&e, &UseScope::LongTerm).is_err());
        assert_eq!(db.memory_seq().unwrap(), before);
        assert!(profile.policy().snapshot().unwrap().grants.is_empty());
        clock.fetch_add(memoweave_lifecycle::retention::DAY_MS + 1, Ordering::AcqRel);
        assert!(!temporary.allows(run));
        assert!(
            sources
                .resolve(&e, &UseScope::RunOnly { run_id: run })
                .is_err()
        );
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while (sources.lifecycle_identity(&e.source).is_ok()
            || !temporary.registry.open_runs().unwrap().is_empty())
            && std::time::Instant::now() < until
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(sources.lifecycle_identity(&e.source).is_err());
        assert!(temporary.registry.open_runs().unwrap().is_empty());
        let next = temporary.open().unwrap();
        let other = source_fixture::source_with_record_hook(
            &sources,
            "Drop-owned R1 canary",
            12,
            UseScope::RunOnly { run_id: next },
            |r| temporary.admit_source(r).unwrap(),
        );
        assert!(sources.lifecycle_identity(&other.source).is_ok());
        drop(temporary);
        assert!(sources.lifecycle_identity(&other.source).is_err());
        let bodies=db.read_view().query(|c|c.query_row("SELECT (SELECT COUNT(*) FROM ing_sources)+(SELECT COUNT(*) FROM ing_revisions)+(SELECT COUNT(*) FROM sto_jobs)",[],|r|r.get::<_,i64>(0))).unwrap();
        assert_eq!(bodies, 0);
        assert_eq!(
            std::fs::read_dir(profile.directory().join("blobs"))
                .unwrap()
                .count(),
            0
        );
    }
}
