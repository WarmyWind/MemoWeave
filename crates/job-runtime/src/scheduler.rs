//! Persistent data work queues. C0 control uses policy's independent channels, never this queue.
use memoweave_domain::{BootId, Epochs, JobId, RevisionRef, RunId, SourceRef, Validate};
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError, TxContext};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cell::RefCell;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Realtime,
    Interactive,
    Background,
}
impl Priority {
    fn value(self) -> u8 {
        match self {
            Self::Realtime => 1,
            Self::Interactive => 2,
            Self::Background => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RetryMode {
    TransientSafe,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Pending,
    Leased,
    CancelRequested,
    RetryWait,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobSpec {
    pub schema_version: u32,
    pub kind: String,
    pub source: SourceRef,
    pub input_revision: RevisionRef,
    pub epochs: Epochs,
    pub model_identity: String,
    pub scope_fingerprint: String,
    pub input_hash: String,
    pub max_retries: u8,
    pub retry_mode: RetryMode,
}
impl JobSpec {
    pub fn key(&self) -> Result<String, JobError> {
        self.epochs.validate().map_err(|_| JobError::Invalid)?;
        self.source.validate().map_err(|_| JobError::Invalid)?;
        let hash_valid = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if self.schema_version != 1
            || self.kind.is_empty()
            || self.kind.len() > 128
            || self.model_identity.is_empty()
            || !hash_valid(&self.scope_fingerprint)
            || !hash_valid(&self.input_hash)
            || self.max_retries > 3
            || self.input_revision.number == 0
            || self.input_revision.number > memoweave_domain::MAX_WIRE_INTEGER
        {
            return Err(JobError::Invalid);
        }
        let value = json!({"schema":self.schema_version,"kind":self.kind,"source":self.source,"input_revision":self.input_revision,"model":self.model_identity,"scope":self.scope_fingerprint,"input_hash":self.input_hash});
        Ok(format!(
            "{:x}",
            Sha256::digest(value.to_string().as_bytes())
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Lease {
    pub job_id: JobId,
    pub token: RunId,
    pub boot_id: BootId,
    pub attempt: u8,
    pub expires_ms: i64,
    pub spec: JobSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobInfo {
    pub job_id: JobId,
    pub state: JobState,
    pub attempts: u8,
    pub next_attempt_ms: i64,
    pub result: Option<Value>,
    pub error_code: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("job storage: {0}")]
    Storage(#[from] StorageError),
    #[error("job encoding: {0}")]
    Encoding(#[from] serde_json::Error),
    #[error("invalid job specification")]
    Invalid,
    #[error("stale or cancelled lease")]
    StaleLease,
    #[error("job is no longer eligible")]
    Ineligible,
    #[error("job not found")]
    NotFound,
}

pub fn migration() -> Migration {
    Migration {
        owner: "STO",
        version: 2,
        tables: &["sto_jobs"],
        sql: "CREATE TABLE sto_jobs(job_id TEXT PRIMARY KEY,job_key TEXT NOT NULL UNIQUE,priority INTEGER NOT NULL,state TEXT NOT NULL,spec_json TEXT NOT NULL,enqueued_ms INTEGER NOT NULL,next_attempt_ms INTEGER NOT NULL,attempts INTEGER NOT NULL,lease_token TEXT,lease_boot TEXT,lease_until_ms INTEGER,result_json TEXT,error_code TEXT); CREATE INDEX sto_jobs_ready ON sto_jobs(state,next_attempt_ms,priority,enqueued_ms);",
    }
}

pub struct JobRuntime {
    writer: ModuleWriter,
    reader: ReadView,
    boot_id: BootId,
    max_active: u32,
    lease_ms: i64,
}
impl JobRuntime {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        max_active: u32,
        lease_ms: i64,
    ) -> Result<Self, JobError> {
        if max_active == 0 || max_active > 32 || !(100..=600_000).contains(&lease_ms) {
            return Err(JobError::Invalid);
        }
        Ok(Self {
            writer,
            reader,
            boot_id: BootId::new(),
            max_active,
            lease_ms,
        })
    }
    fn command(&self, label: &str, epochs: Epochs) -> CommandSpec {
        let key = format!("job:{label}:{}", RunId::new());
        let hash = format!("{:x}", Sha256::digest(key.as_bytes()));
        CommandSpec {
            idempotency_key: key,
            input_hash: hash,
            epochs,
            compare_and_swap: vec![],
        }
    }
    pub fn enqueue(
        &self,
        spec: JobSpec,
        priority: Priority,
        now_ms: i64,
    ) -> Result<JobId, JobError> {
        let key = spec.key()?;
        let id = JobId::new();
        let raw = serde_json::to_string(&spec)?;
        let command = CommandSpec {
            idempotency_key: format!("job:enqueue:{key}"),
            input_hash: key.clone(),
            epochs: spec.epochs.clone(),
            compare_and_swap: vec![],
        };
        let receipt=self.writer.command(&command,||Ok(()),|tx| {
            tx.execute("INSERT INTO sto_jobs(job_id,job_key,priority,state,spec_json,enqueued_ms,next_attempt_ms,attempts) VALUES(?1,?2,?3,'pending',?4,?5,?5,0)",[id.to_string(),key,priority.value().to_string(),raw,now_ms.to_string()])?;
            tx.emit("job.state.changed",json!({"job_id":id,"state":"pending"}))?;Ok(json!(id))
        })?;
        Ok(serde_json::from_value(receipt.result)?)
    }
    pub fn claim(
        &self,
        now_ms: i64,
        eligible: impl Fn(&JobSpec) -> bool,
    ) -> Result<Option<Lease>, JobError> {
        self.claim_selected(None, now_ms, eligible)
    }
    /// Claim one actual enqueued job without rejecting another producer's
    /// pending work in the shared STO queue. Admission and global capacity are
    /// still checked in the same writer transaction.
    pub fn claim_job(
        &self,
        job: JobId,
        now_ms: i64,
        eligible: impl Fn(&JobSpec) -> bool,
    ) -> Result<Option<Lease>, JobError> {
        self.claim_selected(Some(job), now_ms, eligible)
    }
    fn claim_selected(
        &self,
        job: Option<JobId>,
        now_ms: i64,
        eligible: impl Fn(&JobSpec) -> bool,
    ) -> Result<Option<Lease>, JobError> {
        let ready = self.reader.query(|db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sto_jobs WHERE state IN('pending','retry_wait') AND next_attempt_ms<=?1)
                    AND (SELECT count(*) FROM sto_jobs WHERE state IN('leased','cancel_requested')) < ?2",
                (now_ms, self.max_active),
                |row| row.get::<_, bool>(0),
            )
        })?;
        if !ready {
            return Ok(None);
        }
        let command = self.command(
            "claim",
            Epochs {
                policy: 1,
                deletion: 1,
            },
        );
        let selected = RefCell::new(None::<JobSpec>);
        let receipt=self.writer.command(&command,||{
            if selected.borrow().as_ref().is_none_or(&eligible) {Ok(())}else {Err(StorageError::Rejected("job_ineligible".into()))}
        },|tx| {
            let active=tx.query_row("SELECT count(*) FROM sto_jobs WHERE state IN('leased','cancel_requested')",[],|r|r.get::<_,u32>(0))?;
            if active>=self.max_active{return Ok(Value::Null);}
            let candidates=if let Some(id)=job {
                tx.query_map("SELECT job_id,spec_json,attempts FROM sto_jobs WHERE job_id=?1 AND state IN('pending','retry_wait') AND next_attempt_ms<=?2",(id.to_string(),now_ms),|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,u8>(2)?)))?
            }else{tx.query_map("SELECT job_id,spec_json,attempts FROM sto_jobs WHERE state IN('pending','retry_wait') AND next_attempt_ms<=?1 ORDER BY priority,enqueued_ms,job_id LIMIT 128",[now_ms],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,u8>(2)?)))?};
            for (id,raw,attempts) in candidates {
                let spec:JobSpec=serde_json::from_str(&raw).map_err(|_|StorageError::Rejected("corrupt job".into()))?;
                if !eligible(&spec) {
                    tx.execute("UPDATE sto_jobs SET state='cancelled',error_code='ineligible' WHERE job_id=?1",[&id])?;continue;
                }
                let lease=Lease {job_id:serde_json::from_value(json!(id)).map_err(|_|StorageError::Rejected("job identity".into()))?,token:RunId::new(),boot_id:self.boot_id,attempt:attempts+1,expires_ms:now_ms.saturating_add(self.lease_ms),spec};
                *selected.borrow_mut()=Some(lease.spec.clone());
                tx.execute("UPDATE sto_jobs SET state='leased',attempts=attempts+1,lease_token=?1,lease_boot=?2,lease_until_ms=?3 WHERE job_id=?4",[lease.token.to_string(),self.boot_id.to_string(),lease.expires_ms.to_string(),id])?;
                tx.emit("job.state.changed",json!({"job_id":lease.job_id,"state":"leased"}))?;
                return serde_json::to_value(lease).map_err(|_|StorageError::Rejected("lease encoding".into()));
            }
            Ok(Value::Null)
        })?;
        Ok(serde_json::from_value(receipt.result)?)
    }
    fn live(tx: &TxContext<'_>, lease: &Lease, now_ms: i64) -> Result<bool, StorageError> {
        let (live,raw,attempt)=tx.query_row("SELECT state='leased' AND lease_token=?1 AND lease_boot=?2 AND lease_until_ms>?3,spec_json,attempts FROM sto_jobs WHERE job_id=?4",[lease.token.to_string(),lease.boot_id.to_string(),now_ms.to_string(),lease.job_id.to_string()],|r|Ok((r.get::<_,bool>(0)?,r.get::<_,String>(1)?,r.get::<_,u8>(2)?)))?;
        let stored: JobSpec = serde_json::from_str(&raw).map_err(|_| StorageError::Conflict)?;
        let same = serde_json::to_value(&stored).map_err(|_| StorageError::Conflict)?
            == serde_json::to_value(&lease.spec).map_err(|_| StorageError::Conflict)?;
        Ok(live && attempt == lease.attempt && same)
    }
    /// Read-only worker admission. Recheck the stored spec, token, owning boot,
    /// attempt and actual deadline, never the caller's serialized lease alone.
    pub fn permits(
        &self,
        lease: &Lease,
        now_ms: i64,
        eligible: impl Fn(&JobSpec) -> bool,
    ) -> Result<bool, JobError> {
        if lease.boot_id != self.boot_id || !eligible(&lease.spec) {
            return Ok(false);
        }
        let rows=self.reader.query(|db|db.query_map("SELECT spec_json,state,attempts,lease_token,lease_boot,lease_until_ms FROM sto_jobs WHERE job_id=?1",[lease.job_id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,u8>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,Option<i64>>(5)?))))?;
        let Some((raw, state, attempt, token, boot, until)) = rows.first() else {
            return Ok(false);
        };
        let stored: JobSpec = serde_json::from_str(raw)?;
        Ok(state == "leased"
            && *attempt == lease.attempt
            && token.as_deref() == Some(lease.token.to_string().as_str())
            && boot.as_deref() == Some(self.boot_id.to_string().as_str())
            && until.is_some_and(|t| t > now_ms)
            && serde_json::to_value(&stored)? == serde_json::to_value(&lease.spec)?
            && eligible(&stored))
    }
    pub fn complete(
        &self,
        lease: &Lease,
        result: Value,
        now_ms: i64,
        eligible: impl Fn(&JobSpec) -> bool,
    ) -> Result<(), JobError> {
        if result.to_string().len() > 1 << 20 {
            return Err(JobError::Invalid);
        }
        let receipt=self.writer.command(&self.command("complete",lease.spec.epochs.clone()),||if eligible(&lease.spec){Ok(())}else{Err(StorageError::Rejected("job_ineligible".into()))},|tx| {
            if !Self::live(tx,lease,now_ms)? {return Ok(json!({"accepted":false,"reason":"stale"}));}
            if !eligible(&lease.spec) {
                tx.execute("UPDATE sto_jobs SET state='cancelled',lease_token=NULL,error_code='ineligible' WHERE job_id=?1",[lease.job_id.to_string()])?;
                return Ok(json!({"accepted":false,"reason":"ineligible"}));
            }
            tx.execute("UPDATE sto_jobs SET state='succeeded',result_json=?1,lease_token=NULL WHERE job_id=?2",[result.to_string(),lease.job_id.to_string()])?;
            tx.emit("job.state.changed",json!({"job_id":lease.job_id,"state":"succeeded"}))?;Ok(json!({"accepted":true}))
        });
        let receipt = match receipt {
            Err(StorageError::Rejected(code)) if code == "job_ineligible" => {
                self.writer.command(&self.command("reject-result",lease.spec.epochs.clone()),||Ok(()),|tx| {
                    tx.execute("UPDATE sto_jobs SET state='cancelled',lease_token=NULL,error_code='ineligible' WHERE job_id=?1 AND lease_token=?2",[lease.job_id.to_string(),lease.token.to_string()])?;Ok(json!(true))
                })?;
                return Err(JobError::Ineligible);
            }
            other => other?,
        };
        if receipt.result["accepted"] == true {
            Ok(())
        } else if receipt.result["reason"] == "ineligible" {
            Err(JobError::Ineligible)
        } else {
            Err(JobError::StaleLease)
        }
    }
    pub fn renew(
        &self,
        lease: &Lease,
        now_ms: i64,
        eligible: impl Fn(&JobSpec) -> bool,
    ) -> Result<i64, JobError> {
        let until = now_ms.saturating_add(self.lease_ms);
        let receipt = self.writer.command(
            &self.command("renew", lease.spec.epochs.clone()),
            || {
                if eligible(&lease.spec) {
                    Ok(())
                } else {
                    Err(StorageError::Rejected("job_ineligible".into()))
                }
            },
            |tx| {
                if !Self::live(tx, lease, now_ms)? || !eligible(&lease.spec) {
                    return Ok(Value::Null);
                }
                tx.execute(
                    "UPDATE sto_jobs SET lease_until_ms=?1 WHERE job_id=?2",
                    [until.to_string(), lease.job_id.to_string()],
                )?;
                Ok(json!(until))
            },
        )?;
        receipt.result.as_i64().ok_or(JobError::StaleLease)
    }
    pub fn fail(
        &self,
        lease: &Lease,
        code: &str,
        transient: bool,
        now_ms: i64,
    ) -> Result<(), JobError> {
        let retry = transient
            && lease.spec.retry_mode == RetryMode::TransientSafe
            && lease.attempt <= lease.spec.max_retries;
        let next =
            now_ms.saturating_add((1000i64 << lease.attempt.saturating_sub(1).min(6)).min(60_000));
        self.writer.command(&self.command("fail",lease.spec.epochs.clone()),||Ok(()),|tx| {
            if !Self::live(tx,lease,now_ms)? {return Ok(json!(false));}
            tx.execute("UPDATE sto_jobs SET state=?1,next_attempt_ms=?2,error_code=?3,lease_token=NULL WHERE job_id=?4",[if retry {"retry_wait"}else {"failed"}.into(),next.to_string(),code.into(),lease.job_id.to_string()])?;Ok(json!(true))
        }).and_then(|r|if r.result==true {Ok(())}else {Err(StorageError::Conflict)})?;
        Ok(())
    }
    pub fn cancel(&self, id: JobId) -> Result<(), JobError> {
        self.writer.command(&self.command("cancel",Epochs {policy:1,deletion:1}),||Ok(()),|tx| {
            tx.execute("UPDATE sto_jobs SET state=CASE WHEN state='leased' THEN 'cancel_requested' ELSE 'cancelled' END WHERE job_id=?1 AND state IN('pending','retry_wait','leased')",[id.to_string()])?;Ok(json!(true))
        })?;
        Ok(())
    }
    pub fn acknowledge_cancel(&self, lease: &Lease) -> Result<(), JobError> {
        self.writer.command(&self.command("cancel-ack",lease.spec.epochs.clone()),||Ok(()),|tx| {
            tx.execute("UPDATE sto_jobs SET state='cancelled',lease_token=NULL WHERE job_id=?1 AND state='cancel_requested' AND lease_token=?2",[lease.job_id.to_string(),lease.token.to_string()])?;Ok(json!(true))
        })?;
        Ok(())
    }
    pub fn recover(&self, now_ms: i64) -> Result<u32, JobError> {
        let receipt=self.writer.command(&self.command("recover",Epochs {policy:1,deletion:1}),||Ok(()),|tx| {
            let rows=tx.query_map("SELECT job_id,spec_json,attempts,state FROM sto_jobs WHERE state IN('leased','cancel_requested') AND (lease_boot!=?1 OR lease_until_ms<=?2)",[self.boot_id.to_string(),now_ms.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,u8>(2)?,r.get::<_,String>(3)?)))?;
            let count=rows.len();
            for (id,raw,attempts,state) in rows {
                let spec:JobSpec=serde_json::from_str(&raw).map_err(|_|StorageError::Rejected("corrupt job".into()))?;
                let next=if state=="cancel_requested" {"cancelled"} else if spec.retry_mode==RetryMode::TransientSafe&&attempts<=spec.max_retries {"retry_wait"}else {"failed"};
                tx.execute("UPDATE sto_jobs SET state=?1,next_attempt_ms=?2,lease_token=NULL,error_code='lease_expired' WHERE job_id=?3",[next.into(),now_ms.to_string(),id])?;
            }
            Ok(json!(count))
        })?;
        Ok(receipt.result.as_u64().ok_or(JobError::Invalid)? as u32)
    }
    pub fn inspect(&self, id: JobId) -> Result<JobInfo, JobError> {
        let raw=self.reader.query(|c|c.query_row("SELECT state,attempts,next_attempt_ms,result_json,error_code FROM sto_jobs WHERE job_id=?1",[id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u8>(1)?,r.get::<_,i64>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?))))?;
        Ok(JobInfo {
            job_id: id,
            state: serde_json::from_value(json!(raw.0))?,
            attempts: raw.1,
            next_attempt_ms: raw.2,
            result: raw
                .3
                .as_ref()
                .map(|s| serde_json::from_str(s))
                .transpose()?,
            error_code: raw.4,
        })
    }
    pub fn oldest_unprocessed_age_ms(&self, now_ms: i64) -> Result<i64, JobError> {
        let oldest=self.reader.query(|c|c.query_row("SELECT min(enqueued_ms) FROM sto_jobs WHERE state IN('pending','retry_wait','leased','cancel_requested')",[],|r|r.get::<_,Option<i64>>(0)))?;
        Ok(oldest
            .map(|start| now_ms.saturating_sub(start).max(0))
            .unwrap_or(0))
    }
}
