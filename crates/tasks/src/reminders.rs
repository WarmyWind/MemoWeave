//! At-most-once local notice claims. Native notification display belongs to Core.
use super::*;
use chrono::{Duration, NaiveTime, TimeZone};
use chrono_tz::Tz;
use zeroize::Zeroizing;

pub type ReminderClock = Arc<dyn Fn() -> TimeMark + Send + Sync>;
pub type ReminderGate = Arc<dyn Fn(&Task, &TimeMark) -> bool + Send + Sync>;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReminderKind {
    Due,
    Snoozed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReminderState {
    Scheduled,
    Claimed,
    Shown,
    Unknown,
    Cancelled,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Plan {
    key: String,
    task: EntityId,
    generation: u64,
    kind: ReminderKind,
    scheduled: TimeMark,
    valid_until: TimeMark,
    date_only: bool,
    use_scope: UseScope,
    state: ReminderState,
    epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReminderNotice {
    pub key: String,
    pub task: RevisionRef,
    pub title: String,
    pub kind: ReminderKind,
    pub scheduled_at: TimeMark,
    pub date_only: bool,
    pub outcome_unknown: bool,
}
/// Only an actual durable/volatile claim creates this handle. A notice DTO from
/// JSON cannot obtain it or acknowledge a native notification.
pub struct PendingReminder {
    plan: Plan,
    notice: ReminderNotice,
}
impl PendingReminder {
    pub fn notice(&self) -> &ReminderNotice {
        &self.notice
    }
}
impl Drop for ReminderNotice {
    fn drop(&mut self) {
        self.title.zeroize();
    }
}
pub struct ReminderService {
    tasks: Arc<TaskRepository>,
    writer: ModuleWriter,
    reader: ReadView,
    clock: ReminderClock,
    gate: ReminderGate,
    date_notice_time: NaiveTime,
    edits: Mutex<()>,
    temporary: Mutex<BTreeMap<RunId, BTreeMap<String, Plan>>>,
    current_epochs: Arc<dyn Fn() -> Epochs + Send + Sync>,
}
impl ReminderService {
    /// For date-only tasks this is a reminder preference, never an invented
    /// deadline time. The app must label "今日到期，未指定具体时刻".
    pub fn new(
        tasks: Arc<TaskRepository>,
        writer: ModuleWriter,
        reader: ReadView,
        clock: ReminderClock,
        gate: ReminderGate,
        current_epochs: Arc<dyn Fn() -> Epochs + Send + Sync>,
        date_notice_time: (u32, u32),
    ) -> Result<Self, TaskError> {
        let date_notice_time = NaiveTime::from_hms_opt(date_notice_time.0, date_notice_time.1, 0)
            .ok_or(TaskError::Invalid)?;
        Ok(Self {
            tasks,
            writer,
            reader,
            clock,
            gate,
            current_epochs,
            date_notice_time,
            edits: Mutex::new(()),
            temporary: Mutex::new(BTreeMap::new()),
        })
    }
    fn plan(&self, record: &TaskRecord, now: &TimeMark) -> Result<Option<Plan>, TaskError> {
        if matches!(
            record.task.state,
            TaskState::Completed | TaskState::Cancelled
        ) || now.validate().is_err()
        {
            return Ok(None);
        }
        let snooze = record
            .snoozed_until
            .as_ref()
            .map(|until| {
                if until.validate().is_err() {
                    return Err(TaskError::Invalid);
                }
                let mut end = until.clone();
                end.utc = until
                    .utc
                    .checked_add_signed(Duration::minutes(5))
                    .ok_or(TaskError::Invalid)?;
                Ok((until.clone(), end))
            })
            .transpose()?
            .filter(|(_, end)| now.utc < end.utc);
        let (kind, scheduled, end, date_only) = if let Some((until, end)) = snooze {
            (ReminderKind::Snoozed, until, end, false)
        } else {
            use memoweave_domain::calendar::CalendarResolution;
            let CalendarResolution::Date {
                date,
                timezone,
                exact_utc,
                ..
            } = &record.task.due
            else {
                return Ok(None);
            };
            let zone: Tz = timezone.parse().map_err(|_| TaskError::Invalid)?;
            let (utc, end, date_only) = if let Some(exact) = exact_utc {
                (
                    *exact,
                    exact
                        .checked_add_signed(Duration::minutes(5))
                        .ok_or(TaskError::Invalid)?,
                    false,
                )
            } else {
                let Some(start) = zone
                    .from_local_datetime(&date.and_time(self.date_notice_time))
                    .single()
                else {
                    return Ok(None);
                };
                let Some(next) = date.succ_opt().and_then(|date| {
                    zone.from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
                        .single()
                }) else {
                    return Ok(None);
                };
                (start.to_utc(), next.to_utc(), true)
            };
            (
                ReminderKind::Due,
                TimeMark {
                    utc,
                    original_timezone: timezone.clone(),
                    uncertainty_ms: 0,
                },
                TimeMark {
                    utc: end,
                    original_timezone: timezone.clone(),
                    uncertainty_ms: 0,
                },
                date_only,
            )
        };
        if now.utc >= end.utc {
            return Ok(None);
        }
        let key = assignment::digest(&(
            record.task.task_id,
            record.reminder_generation,
            &kind,
            scheduled.utc.timestamp_millis(),
        ))?;
        Ok(Some(Plan {
            key,
            task: record.task.task_id,
            generation: record.reminder_generation,
            kind,
            scheduled,
            valid_until: end,
            date_only,
            use_scope: record.task.use_scope.clone(),
            state: ReminderState::Scheduled,
            epochs: (self.current_epochs)(),
        }))
    }
    fn load(&self, key: &str, scope: &UseScope) -> Result<Option<Plan>, TaskError> {
        if let UseScope::RunOnly { run_id } = scope {
            return Ok(self
                .temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .and_then(|r| r.get(key))
                .cloned());
        }
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT record_json FROM tsk_reminder_plans WHERE reminder_key=?1",
                    [key],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| TaskError::Persistence)?;
        rows.first()
            .map(|r| serde_json::from_str(r).map_err(|_| TaskError::Persistence))
            .transpose()
    }
    fn live(&self, plan: &Plan) -> bool {
        let now = (self.clock)();
        plan.epochs == (self.current_epochs)()
            && self.tasks.task(plan.task, &plan.use_scope).is_ok_and(|r| {
                (self.gate)(&r.task, &now)
                    && self
                        .plan(&r, &now)
                        .is_ok_and(|p| p.is_some_and(|p| p.key == plan.key))
            })
    }
    fn cancel_scheduled(&self, record: &TaskRecord, epochs: &Epochs) -> Result<(), TaskError> {
        let task = record.task.task_id;
        if let UseScope::RunOnly { run_id } = &record.task.use_scope {
            if let Some(rows) = self
                .temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get_mut(run_id)
            {
                for plan in rows.values_mut() {
                    if plan.task == task && plan.state == ReminderState::Scheduled {
                        plan.state = ReminderState::Cancelled;
                    }
                }
            }
            return Ok(());
        }
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT record_json FROM tsk_reminder_plans WHERE task_id=?1 AND state=?2",
                    rusqlite::params![
                        task.to_string(),
                        serde_json::to_string(&ReminderState::Scheduled).unwrap()
                    ],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| TaskError::Persistence)?;
        if rows.is_empty() {
            return Ok(());
        }
        let spec = CommandSpec {
            idempotency_key: format!(
                "tsk:reminder:cancel:{task}:{}:{}:{}",
                record.task.revision.revision_id, epochs.policy, epochs.deletion
            ),
            input_hash: assignment::digest(&(task, &record.task.revision, epochs))?,
            epochs: epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if *epochs==(self.current_epochs)()&&self.tasks.task(task,&record.task.use_scope).is_ok_and(|r|r.task.revision==record.task.revision&&(self.gate)(&r.task,&(self.clock)())){Ok(())}else{Err(StorageError::Rejected("reminder_cancel_changed".into()))},|tx|{
            for raw in &rows {let mut plan:Plan=serde_json::from_str(raw).map_err(|_|StorageError::Rejected("invalid_reminder".into()))?;plan.state=ReminderState::Cancelled;
                tx.execute("UPDATE tsk_reminder_plans SET state=?1,record_json=?2 WHERE reminder_key=?3 AND state=?4",rusqlite::params![serde_json::to_string(&plan.state).unwrap(),serde_json::to_string(&plan).unwrap(),plan.key,serde_json::to_string(&ReminderState::Scheduled).unwrap()])?;}
            Ok(json!({"task":task,"cancelled_pending":true}))
        }).map_err(|_|TaskError::Unavailable)?;
        Ok(())
    }
    fn persist(
        &self,
        plan: &Plan,
        epochs: &Epochs,
        expected: Option<ReminderState>,
    ) -> Result<bool, TaskError> {
        if epochs.validate().is_err() || *epochs != plan.epochs || !self.live(plan) {
            return Err(TaskError::Unavailable);
        }
        if let UseScope::RunOnly { run_id } = &plan.use_scope {
            let mut runs = self.temporary.lock().map_err(|_| TaskError::Persistence)?;
            if runs.len() >= 64 && !runs.contains_key(run_id) {
                return Err(TaskError::Unavailable);
            }
            let run = runs.entry(*run_id).or_default();
            if run.len() >= 4096 && !run.contains_key(&plan.key) {
                return Err(TaskError::Unavailable);
            }
            if run.get(&plan.key).map(|p| p.state.clone()) != expected {
                return Err(TaskError::Conflict);
            }
            for old in run.values_mut() {
                if old.task == plan.task
                    && old.key != plan.key
                    && old.state == ReminderState::Scheduled
                {
                    old.state = ReminderState::Cancelled;
                }
            }
            run.insert(plan.key.clone(), plan.clone());
            return Ok(true);
        }
        let state = serde_json::to_string(&plan.state).unwrap();
        let expected_json = expected.as_ref().map(|s| serde_json::to_string(s).unwrap());
        let spec = CommandSpec {
            idempotency_key: format!(
                "tsk:reminder:{}:{state}:{}:{}",
                plan.key, epochs.policy, epochs.deletion
            ),
            input_hash: assignment::digest(plan)?,
            epochs: epochs.clone(),
            compare_and_swap: vec![],
        };
        let receipt=self.writer.command(&spec,||if self.live(plan){Ok(())}else{Err(StorageError::Rejected("reminder_gate_changed".into()))},|tx|{
            let previous=tx.query_map("SELECT state FROM tsk_reminder_plans WHERE reminder_key=?1",[&plan.key],|r|r.get::<_,String>(0))?;
            if previous.first()!=expected_json.as_ref(){return Err(StorageError::Conflict);}
            let mut cancelled=tx.query_map("SELECT record_json FROM tsk_reminder_plans WHERE task_id=?1 AND reminder_key<>?2 AND state=?3",rusqlite::params![plan.task.to_string(),&plan.key,serde_json::to_string(&ReminderState::Scheduled).unwrap()],|r|r.get::<_,String>(0))?;
            for raw in &mut cancelled {let mut old:Plan=serde_json::from_str(raw).map_err(|_|StorageError::Rejected("corrupt_reminder".into()))?;old.state=ReminderState::Cancelled;
                tx.execute("UPDATE tsk_reminder_plans SET state=?1,record_json=?2 WHERE reminder_key=?3",rusqlite::params![serde_json::to_string(&old.state).unwrap(),serde_json::to_string(&old).unwrap(),old.key])?;}
            tx.execute("INSERT INTO tsk_reminder_plans VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(reminder_key) DO UPDATE SET state=excluded.state,record_json=excluded.record_json",
                rusqlite::params![plan.key,plan.task.to_string(),plan.generation as i64,plan.scheduled.utc.timestamp_millis(),state,serde_json::to_string(plan).unwrap()])?;
            tx.emit("task.reminder.changed",json!({"key":plan.key,"task":plan.task,"state":plan.state}))?;Ok(json!({"key":plan.key,"state":plan.state}))
        }).map_err(|e|match e{StorageError::Conflict=>TaskError::Conflict,StorageError::Rejected(_)=>TaskError::Unavailable,_=>TaskError::Persistence})?;
        Ok(!receipt.replayed)
    }
    /// Reconciles one task, claiming a due notice before handing it to Core.
    /// Restart/retransmit does not redisplay a Claimed/Shown/Unknown notice.
    pub fn poll(
        &self,
        task: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<Option<PendingReminder>, TaskError> {
        if epochs.validate().is_err() || *epochs != (self.current_epochs)() {
            return Err(TaskError::Unavailable);
        }
        let _edit = self.edits.lock().map_err(|_| TaskError::Persistence)?;
        let record = self.tasks.task(task, scope)?;
        let now = (self.clock)();
        if !(self.gate)(&record.task, &now) {
            return Err(TaskError::Unavailable);
        }
        let Some(plan) = self.plan(&record, &now)? else {
            self.cancel_scheduled(&record, epochs)?;
            return Ok(None);
        };
        let mut plan = if let Some(old) = self.load(&plan.key, scope)? {
            if old.state == ReminderState::Scheduled && old.epochs != plan.epochs {
                self.persist(&plan, epochs, Some(ReminderState::Scheduled))?;
                self.load(&plan.key, scope)?.ok_or(TaskError::Persistence)?
            } else {
                old
            }
        } else {
            self.persist(&plan, epochs, None)?;
            self.load(&plan.key, scope)?.ok_or(TaskError::Persistence)?
        };
        if plan.state != ReminderState::Scheduled || now.utc < plan.scheduled.utc {
            return Ok(None);
        }
        plan.state = ReminderState::Claimed;
        if !self.persist(&plan, epochs, Some(ReminderState::Scheduled))? {
            return Ok(None);
        }
        if !self.live(&plan) {
            return Err(TaskError::Unavailable);
        }
        let notice = ReminderNotice {
            key: plan.key.clone(),
            task: record.task.revision.clone(),
            title: record.task.title.clone(),
            kind: plan.kind.clone(),
            scheduled_at: plan.scheduled.clone(),
            date_only: plan.date_only,
            outcome_unknown: !record.task.outcome_known,
        };
        Ok(Some(PendingReminder { plan, notice }))
    }
    pub fn serialized_notice(
        &self,
        pending: &PendingReminder,
    ) -> Result<Zeroizing<Vec<u8>>, TaskError> {
        let record = self
            .tasks
            .task(pending.plan.task, &pending.plan.use_scope)?;
        if record.task.revision != pending.notice.task || !self.live(&pending.plan) {
            return Err(TaskError::Unavailable);
        }
        let bytes =
            Zeroizing::new(serde_json::to_vec(&pending.notice).map_err(|_| TaskError::Invalid)?);
        if !self.live(&pending.plan) {
            return Err(TaskError::Unavailable);
        }
        Ok(bytes)
    }
    /// `shown` is the trusted native adapter's result, not proof of user reading.
    pub fn acknowledge(
        &self,
        pending: &PendingReminder,
        shown: bool,
        epochs: &Epochs,
    ) -> Result<(), TaskError> {
        let _edit = self.edits.lock().map_err(|_| TaskError::Persistence)?;
        let mut plan = pending.plan.clone();
        plan.state = if shown {
            ReminderState::Shown
        } else {
            ReminderState::Unknown
        };
        if self
            .load(&plan.key, &plan.use_scope)?
            .is_some_and(|r| r.state == plan.state)
        {
            return Ok(());
        }
        self.persist(&plan, epochs, Some(ReminderState::Claimed))
            .map(|_| ())
    }
    pub fn end_run(&self, run: RunId) -> Result<(), TaskError> {
        let _edit = self.edits.lock().map_err(|_| TaskError::Persistence)?;
        self.temporary
            .lock()
            .map_err(|_| TaskError::Persistence)?
            .remove(&run);
        Ok(())
    }
}
