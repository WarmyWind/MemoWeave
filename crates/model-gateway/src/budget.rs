//! Durable admission reservations. Unknown outcomes consume their reservation;
//! a process restart cannot turn a possibly sent request into a free retry.
use chrono::{DateTime, Utc};
use memoweave_domain::{Epochs, JobId, MAX_WIRE_INTEGER, RunId};
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError, rusqlite};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const MIN_BUDGET_LIMIT: u64 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BudgetResetPeriod {
    #[default]
    Manual,
    Daily,
    Monthly,
}
impl BudgetResetPeriod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Daily => "daily",
            Self::Monthly => "monthly",
        }
    }
    pub fn parse(raw: &str) -> Result<Self, BudgetError> {
        match raw.trim() {
            "manual" => Ok(Self::Manual),
            "daily" => Ok(Self::Daily),
            "monthly" => Ok(Self::Monthly),
            _ => Err(BudgetError::Invalid),
        }
    }
    pub fn period_key(self, now: DateTime<Utc>) -> Option<String> {
        match self {
            Self::Manual => None,
            Self::Daily => Some(now.format("%Y-%m-%d").to_string()),
            Self::Monthly => Some(now.format("%Y-%m").to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetAccountStatus {
    pub account: String,
    pub limit: u64,
    pub spent: u64,
    pub reserved: u64,
    pub remaining: Option<u64>,
    pub unit: BudgetUnit,
    pub unlimited: bool,
    pub reset_period: BudgetResetPeriod,
    pub period_key: Option<String>,
    pub last_reset_at: Option<String>,
    pub period_rolled_over: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum BudgetError {
    #[error("budget unavailable or exhausted")]
    Exhausted,
    #[error("budget operation conflict")]
    Conflict,
    #[error("invalid budget configuration")]
    Invalid,
    #[error("budget storage unavailable")]
    Storage,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BudgetUnit {
    Tokens,
    MicroCurrency { currency: String },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Price {
    pub version: String,
    pub unit: BudgetUnit,
    /// Required for currency accounting. No guessed provider prices.
    pub input_micro_per_million: Option<u64>,
    pub output_micro_per_million: Option<u64>,
}
impl Price {
    pub fn units(&self, input: u64, output: u64) -> Result<u64, BudgetError> {
        if self.version.is_empty()
            || self.version.len() > 128
            || input > MAX_WIRE_INTEGER
            || output > MAX_WIRE_INTEGER
        {
            return Err(BudgetError::Invalid);
        }
        let units = match &self.unit {
            BudgetUnit::Tokens => u128::from(input) + u128::from(output),
            BudgetUnit::MicroCurrency { currency } => {
                if currency.len() != 3 || !currency.bytes().all(|c| c.is_ascii_uppercase()) {
                    return Err(BudgetError::Invalid);
                }
                let (Some(a), Some(b)) =
                    (self.input_micro_per_million, self.output_micro_per_million)
                else {
                    return Err(BudgetError::Invalid);
                };
                if a > MAX_WIRE_INTEGER || b > MAX_WIRE_INTEGER {
                    return Err(BudgetError::Invalid);
                }
                (u128::from(input) * u128::from(a) + u128::from(output) * u128::from(b))
                    .div_ceil(1_000_000)
            }
        };
        if units > u128::from(MAX_WIRE_INTEGER) {
            return Err(BudgetError::Invalid);
        }
        Ok(units as u64)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetQuote {
    pub price: Price,
    pub input_tokens_estimate: u64,
    pub max_output_tokens: u64,
}
impl BudgetQuote {
    pub fn units(&self) -> Result<u64, BudgetError> {
        self.price
            .units(self.input_tokens_estimate, self.max_output_tokens)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetBalance {
    pub limit: u64,
    pub spent: u64,
    pub reserved: u64,
    pub unit: BudgetUnit,
}
pub fn migration() -> Migration {
    Migration {
        owner: "MDL",
        version: 1,
        tables: &["mdl_budget_accounts", "mdl_budget_calls"],
        sql: "CREATE TABLE mdl_budget_accounts(account_id TEXT PRIMARY KEY,unit_json TEXT NOT NULL,limit_units INTEGER NOT NULL,spent INTEGER NOT NULL,reserved INTEGER NOT NULL); CREATE TABLE mdl_budget_calls(operation_id TEXT PRIMARY KEY,account_id TEXT NOT NULL,input_hash TEXT NOT NULL,quote_json TEXT NOT NULL,reserved_units INTEGER NOT NULL,status TEXT NOT NULL,charged_units INTEGER,estimated INTEGER,usage_json TEXT,audit_json TEXT NOT NULL); CREATE INDEX mdl_budget_calls_account ON mdl_budget_calls(account_id);",
    }
}
pub fn policy_migration() -> Migration {
    Migration {
        owner: "MDL",
        version: 2,
        tables: &["mdl_budget_policies"],
        sql: "CREATE TABLE mdl_budget_policies(account_id TEXT PRIMARY KEY,unlimited INTEGER NOT NULL DEFAULT 0,reset_period TEXT NOT NULL DEFAULT 'manual',period_key TEXT,last_reset_at TEXT);",
    }
}
fn store(_: impl std::fmt::Display) -> BudgetError {
    BudgetError::Storage
}
fn hash(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string()))
}
pub struct BudgetLedger {
    writer: ModuleWriter,
    reader: ReadView,
    has_policy_table: bool,
}
impl BudgetLedger {
    pub fn new(writer: ModuleWriter, reader: ReadView) -> Self {
        let has_policy_table = reader
            .query(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='mdl_budget_policies'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
            })
            .is_ok_and(|n| n == 1);
        Self {
            writer,
            reader,
            has_policy_table,
        }
    }
    pub fn ensure_configured(
        &self,
        account: &str,
        unit: BudgetUnit,
        default_limit: u64,
        epochs: Epochs,
    ) -> Result<(), BudgetError> {
        if account.is_empty() || account.len() > 128 || default_limit > MAX_WIRE_INTEGER {
            return Err(BudgetError::Invalid);
        }
        let exists = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM mdl_budget_accounts WHERE account_id=?1)",
                    [account],
                    |r| r.get::<_, bool>(0),
                )
            })
            .map_err(store)?;
        if exists {
            return Ok(());
        }
        self.configure(account, unit, default_limit, epochs)
    }
    pub fn configure(
        &self,
        account: &str,
        unit: BudgetUnit,
        limit: u64,
        epochs: Epochs,
    ) -> Result<(), BudgetError> {
        if account.is_empty() || account.len() > 128 || limit > MAX_WIRE_INTEGER {
            return Err(BudgetError::Invalid);
        }
        let value = json!([account, unit, limit]);
        let spec = CommandSpec {
            idempotency_key: format!("mdl:budget:account:{account}"),
            input_hash: hash(&value),
            epochs,
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &spec,
                || Ok(()),
                |tx| {
                    tx.execute(
                        "INSERT INTO mdl_budget_accounts VALUES(?1,?2,?3,0,0)",
                        (account, serde_json::to_string(&unit).unwrap(), limit as i64),
                    )?;
                    Ok(json!(null))
                },
            )
            .map_err(store)?;
        Ok(())
    }
    fn read_policy(
        &self,
        account: &str,
    ) -> Result<(bool, BudgetResetPeriod, Option<String>, Option<String>), BudgetError> {
        if !self.has_policy_table {
            return Ok((false, BudgetResetPeriod::Manual, None, None));
        }
        let row = self.reader.query(|c| {
            c.query_row(
                "SELECT unlimited,reset_period,period_key,last_reset_at FROM mdl_budget_policies WHERE account_id=?1",
                [account],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? != 0,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
        });
        match row {
            Ok((unlimited, period, period_key, last_reset_at)) => Ok((
                unlimited,
                BudgetResetPeriod::parse(&period).unwrap_or(BudgetResetPeriod::Manual),
                period_key,
                last_reset_at,
            )),
            Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
                Ok((false, BudgetResetPeriod::Manual, None, None))
            }
            Err(e) => Err(store(e)),
        }
    }
    pub fn status(&self, account: &str) -> Result<BudgetAccountStatus, BudgetError> {
        self.status_at(account, Utc::now())
    }
    pub fn status_at(
        &self,
        account: &str,
        now: DateTime<Utc>,
    ) -> Result<BudgetAccountStatus, BudgetError> {
        let (limit, spent, reserved, unit_raw) = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT limit_units,spent,reserved,unit_json FROM mdl_budget_accounts WHERE account_id=?1",
                    [account],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    },
                )
            })
            .map_err(store)?;
        if [limit, spent, reserved]
            .iter()
            .any(|v| *v < 0 || *v > MAX_WIRE_INTEGER as i64)
        {
            return Err(BudgetError::Storage);
        }
        let unit: BudgetUnit = serde_json::from_str(&unit_raw).map_err(store)?;
        let (unlimited, reset_period, period_key, last_reset_at) = self.read_policy(account)?;
        let current_key = reset_period.period_key(now);
        let period_rolled_over = current_key.is_some() && period_key != current_key;
        let effective_spent = if period_rolled_over { 0 } else { spent as u64 };
        let effective_period_key = if period_rolled_over {
            current_key
        } else {
            period_key
        };
        let effective_last_reset = if period_rolled_over {
            Some(now.to_rfc3339())
        } else {
            last_reset_at
        };
        let limit_u64 = limit as u64;
        let reserved_u64 = reserved as u64;
        let remaining = (!unlimited).then(|| {
            limit_u64.saturating_sub(effective_spent.saturating_add(reserved_u64))
        });
        Ok(BudgetAccountStatus {
            account: account.to_owned(),
            limit: limit_u64,
            spent: effective_spent,
            reserved: reserved_u64,
            remaining,
            unit,
            unlimited,
            reset_period,
            period_key: effective_period_key,
            last_reset_at: effective_last_reset,
            period_rolled_over,
        })
    }
    pub fn status_or_default(
        &self,
        account: &str,
        default_unit: BudgetUnit,
        default_limit: u64,
        now: DateTime<Utc>,
    ) -> Result<BudgetAccountStatus, BudgetError> {
        let row = self.reader.query(|c| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM mdl_budget_accounts WHERE account_id=?1)",
                [account],
                |r| r.get::<_, bool>(0),
            )
        });
        match row {
            Ok(true) => self.status_at(account, now),
            Ok(false) => {
                let (unlimited, reset_period, period_key, last_reset_at) =
                    self.read_policy(account)?;
                let current_key = reset_period.period_key(now);
                let effective_key = if current_key.is_some() {
                    current_key
                } else {
                    period_key
                };
                Ok(BudgetAccountStatus {
                    account: account.to_owned(),
                    limit: default_limit,
                    spent: 0,
                    reserved: 0,
                    remaining: (!unlimited).then_some(default_limit),
                    unit: default_unit,
                    unlimited,
                    reset_period,
                    period_key: effective_key,
                    last_reset_at,
                    period_rolled_over: false,
                })
            }
            Err(e) => Err(store(e)),
        }
    }
    pub fn rollover_if_due(
        &self,
        account: &str,
        epochs: Epochs,
        now: DateTime<Utc>,
    ) -> Result<bool, BudgetError> {
        if !self.has_policy_table {
            return Ok(false);
        }
        let status = match self.status_at(account, now) {
            Ok(s) => s,
            Err(_) => return Ok(false),
        };
        if !status.period_rolled_over {
            return Ok(false);
        }
        let reset_at = now.to_rfc3339();
        let value = json!(["rollover", account, status.period_key, reset_at]);
        let spec = CommandSpec {
            idempotency_key: format!("mdl:budget:rollover:{}", RunId::new()),
            input_hash: hash(&value),
            epochs,
            compare_and_swap: vec![],
        };
        let result = self
            .writer
            .command(
                &spec,
                || Ok(()),
                |tx| {
                    let row = tx.query_row(
                        "SELECT unlimited,reset_period,period_key FROM mdl_budget_policies WHERE account_id=?1",
                        [account],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, Option<String>>(2)?,
                            ))
                        },
                    );
                    let Ok((unlimited, period_str, stored_key)) = row else {
                        return Ok(json!({"rolled": false}));
                    };
                    let period =
                        BudgetResetPeriod::parse(&period_str).unwrap_or(BudgetResetPeriod::Manual);
                    let cur_key = period.period_key(now);
                    if cur_key.is_some() && stored_key != cur_key {
                        tx.execute(
                            "UPDATE mdl_budget_accounts SET spent=0 WHERE account_id=?1",
                            [account],
                        )?;
                        tx.execute(
                            "INSERT INTO mdl_budget_policies(account_id,unlimited,reset_period,period_key,last_reset_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(account_id) DO UPDATE SET period_key=excluded.period_key,last_reset_at=excluded.last_reset_at",
                            (account, unlimited, period.as_str(), cur_key, &reset_at),
                        )?;
                        Ok(json!({"rolled": true}))
                    } else {
                        Ok(json!({"rolled": false}))
                    }
                },
            )
            .map_err(store)?;
        Ok(result.result["rolled"].as_bool().unwrap_or(false))
    }
    #[allow(clippy::too_many_arguments)]
    pub fn update_policy(
        &self,
        account: &str,
        unit: BudgetUnit,
        default_limit: u64,
        limit_tokens: Option<u64>,
        unlimited: Option<bool>,
        reset_period: Option<BudgetResetPeriod>,
        epochs: Epochs,
        now: DateTime<Utc>,
    ) -> Result<BudgetAccountStatus, BudgetError> {
        if !self.has_policy_table
            || account.is_empty()
            || account.len() > 128
            || default_limit < MIN_BUDGET_LIMIT
            || default_limit > MAX_WIRE_INTEGER
            || (limit_tokens.is_none() && unlimited.is_none() && reset_period.is_none())
            || limit_tokens.is_some_and(|l| l < MIN_BUDGET_LIMIT || l > MAX_WIRE_INTEGER)
        {
            return Err(BudgetError::Invalid);
        }
        let unit_json = serde_json::to_string(&unit).map_err(store)?;
        let initial_limit = limit_tokens.unwrap_or(default_limit) as i64;
        let reset_at = now.to_rfc3339();
        let value = json!(["update_policy", account, limit_tokens, unlimited, reset_period, &reset_at]);
        let spec = CommandSpec {
            idempotency_key: format!("mdl:budget:policy:{}", RunId::new()),
            input_hash: hash(&value),
            epochs,
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &spec,
                || Ok(()),
                |tx| {
                    tx.execute(
                        "INSERT OR IGNORE INTO mdl_budget_accounts VALUES(?1,?2,?3,0,0)",
                        (account, &unit_json, initial_limit),
                    )?;
                    if let Some(new_limit) = limit_tokens {
                        tx.execute(
                            "UPDATE mdl_budget_accounts SET limit_units=?1 WHERE account_id=?2",
                            (new_limit as i64, account),
                        )?;
                    }
                    let existing = tx.query_row(
                        "SELECT unlimited,reset_period,period_key,last_reset_at FROM mdl_budget_policies WHERE account_id=?1",
                        [account],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)? != 0,
                                r.get::<_, String>(1)?,
                                r.get::<_, Option<String>>(2)?,
                                r.get::<_, Option<String>>(3)?,
                            ))
                        },
                    );
                    let (old_unlimited, old_period_str, old_key, old_reset) = match existing {
                        Ok(row) => row,
                        Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
                            (false, "manual".into(), None, None)
                        }
                        Err(e) => return Err(e),
                    };
                    let old_period = BudgetResetPeriod::parse(&old_period_str)
                        .unwrap_or(BudgetResetPeriod::Manual);
                    let next_unlimited = unlimited.unwrap_or(old_unlimited);
                    let next_period = reset_period.unwrap_or(old_period);
                    let mut next_reset = old_reset;
                    let next_key = match next_period {
                        BudgetResetPeriod::Manual => None,
                        BudgetResetPeriod::Daily | BudgetResetPeriod::Monthly => {
                            let cur = next_period.period_key(now);
                            if next_period == old_period
                                && old_key.is_some()
                                && old_key != cur
                            {
                                tx.execute(
                                    "UPDATE mdl_budget_accounts SET spent=0 WHERE account_id=?1",
                                    [account],
                                )?;
                                next_reset = Some(reset_at.clone());
                            }
                            cur
                        }
                    };
                    tx.execute(
                        "INSERT INTO mdl_budget_policies(account_id,unlimited,reset_period,period_key,last_reset_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(account_id) DO UPDATE SET unlimited=excluded.unlimited,reset_period=excluded.reset_period,period_key=excluded.period_key,last_reset_at=excluded.last_reset_at",
                        (
                            account,
                            i64::from(next_unlimited),
                            next_period.as_str(),
                            next_key,
                            next_reset,
                        ),
                    )?;
                    Ok(json!(null))
                },
            )
            .map_err(store)?;
        self.status_at(account, now)
    }
    pub fn reset_spent(
        &self,
        account: &str,
        unit: BudgetUnit,
        default_limit: u64,
        epochs: Epochs,
        now: DateTime<Utc>,
    ) -> Result<BudgetAccountStatus, BudgetError> {
        if !self.has_policy_table
            || account.is_empty()
            || account.len() > 128
            || default_limit < MIN_BUDGET_LIMIT
            || default_limit > MAX_WIRE_INTEGER
        {
            return Err(BudgetError::Invalid);
        }
        let unit_json = serde_json::to_string(&unit).map_err(store)?;
        let reset_at = now.to_rfc3339();
        let value = json!(["reset_spent", account, &reset_at]);
        let spec = CommandSpec {
            idempotency_key: format!("mdl:budget:reset:{}", RunId::new()),
            input_hash: hash(&value),
            epochs,
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &spec,
                || Ok(()),
                |tx| {
                    tx.execute(
                        "INSERT OR IGNORE INTO mdl_budget_accounts VALUES(?1,?2,?3,0,0)",
                        (account, &unit_json, default_limit as i64),
                    )?;
                    tx.execute(
                        "UPDATE mdl_budget_accounts SET spent=0 WHERE account_id=?1",
                        [account],
                    )?;
                    let existing = tx.query_row(
                        "SELECT unlimited,reset_period FROM mdl_budget_policies WHERE account_id=?1",
                        [account],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                    );
                    let (unlimited_int, period_str) = match existing {
                        Ok(row) => row,
                        Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
                            (0, "manual".into())
                        }
                        Err(e) => return Err(e),
                    };
                    let period = BudgetResetPeriod::parse(&period_str)
                        .unwrap_or(BudgetResetPeriod::Manual);
                    let period_key = period.period_key(now);
                    tx.execute(
                        "INSERT INTO mdl_budget_policies(account_id,unlimited,reset_period,period_key,last_reset_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(account_id) DO UPDATE SET period_key=excluded.period_key,last_reset_at=excluded.last_reset_at",
                        (
                            account,
                            unlimited_int,
                            period.as_str(),
                            period_key,
                            &reset_at,
                        ),
                    )?;
                    Ok(json!(null))
                },
            )
            .map_err(store)?;
        self.status_at(account, now)
    }
    pub fn balance(&self, account: &str) -> Result<BudgetBalance, BudgetError> {
        let status = self.status_at(account, Utc::now())?;
        Ok(BudgetBalance {
            limit: status.limit,
            spent: status.spent,
            reserved: status.reserved,
            unit: status.unit,
        })
    }
    pub fn reserve(
        &self,
        account: &str,
        id: JobId,
        input_hash: &str,
        quote: &BudgetQuote,
        audit: &Value,
        epochs: Epochs,
    ) -> Result<(), BudgetError> {
        self.reserve_at(account, id, input_hash, quote, audit, epochs, Utc::now())
    }
    #[allow(clippy::too_many_arguments)]
    pub fn reserve_at(
        &self,
        account: &str,
        id: JobId,
        input_hash: &str,
        quote: &BudgetQuote,
        audit: &Value,
        epochs: Epochs,
        now: DateTime<Utc>,
    ) -> Result<(), BudgetError> {
        let amount = quote.units()? as i64;
        if input_hash.len() != 64 || !input_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(BudgetError::Invalid);
        }
        let input = json!([account, id, input_hash, quote, audit]);
        let spec = CommandSpec {
            idempotency_key: format!("mdl:budget:reserve:{id}"),
            input_hash: hash(&input),
            epochs,
            compare_and_swap: vec![],
        };
        let expected_unit = serde_json::to_string(&quote.price.unit).unwrap();
        let has_policy = self.has_policy_table;
        let reset_at = now.to_rfc3339();
        self.writer
            .command(
                &spec,
                || Ok(()),
                |tx| {
                    let unlimited = if has_policy {
                        let policy_row = tx.query_row(
                            "SELECT unlimited,reset_period,period_key FROM mdl_budget_policies WHERE account_id=?1",
                            [account],
                            |r| {
                                Ok((
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, Option<String>>(2)?,
                                ))
                            },
                        );
                        let (unlimited_int, period_str, stored_key) = match policy_row {
                            Ok(r) => r,
                            Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
                                (0, "manual".into(), None)
                            }
                            Err(e) => return Err(e),
                        };
                        let period = BudgetResetPeriod::parse(&period_str)
                            .unwrap_or(BudgetResetPeriod::Manual);
                        let cur_key = period.period_key(now);
                        if cur_key.is_some() && stored_key != cur_key {
                            tx.execute(
                                "UPDATE mdl_budget_accounts SET spent=0 WHERE account_id=?1",
                                [account],
                            )?;
                            tx.execute(
                                "INSERT INTO mdl_budget_policies(account_id,unlimited,reset_period,period_key,last_reset_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(account_id) DO UPDATE SET period_key=excluded.period_key,last_reset_at=excluded.last_reset_at",
                                (account, unlimited_int, period.as_str(), cur_key, &reset_at),
                            )?;
                        }
                        unlimited_int != 0
                    } else {
                        false
                    };
                    let updated = if unlimited {
                        let ceiling = MAX_WIRE_INTEGER as i64;
                        tx.execute(
                            "UPDATE mdl_budget_accounts SET reserved=reserved+?1 WHERE account_id=?2 AND unit_json=?3 AND spent<=?4 AND reserved<=?4-spent AND ?1<=?4-spent-reserved",
                            (amount, account, &expected_unit, ceiling),
                        )?
                    } else {
                        tx.execute(
                            "UPDATE mdl_budget_accounts SET reserved=reserved+?1 WHERE account_id=?2 AND unit_json=?3 AND spent<=limit_units AND reserved<=limit_units-spent AND ?1<=limit_units-spent-reserved",
                            (amount, account, &expected_unit),
                        )?
                    };
                    if updated != 1 {
                        return Err(StorageError::Rejected("budget_exhausted".into()));
                    }
                    tx.execute(
                        "INSERT INTO mdl_budget_calls VALUES(?1,?2,?3,?4,?5,'reserved',NULL,NULL,NULL,?6)",
                        (
                            id.to_string(),
                            account,
                            input_hash,
                            serde_json::to_string(quote).unwrap(),
                            amount,
                            audit.to_string(),
                        ),
                    )?;
                    Ok(json!(null))
                },
            )
            .map_err(|e| match e {
                StorageError::Rejected(_) => BudgetError::Exhausted,
                StorageError::Conflict => BudgetError::Conflict,
                _ => BudgetError::Storage,
            })?;
        Ok(())
    }
    /// One durable transition owns the right to call the transport. This is
    /// deliberately not an idempotent send acknowledgement.
    pub fn begin_send(&self, id: JobId, epochs: Epochs) -> Result<bool, BudgetError> {
        let spec = CommandSpec {
            idempotency_key: format!("mdl:budget:send:{}", memoweave_domain::RunId::new()),
            input_hash: hash(&json!(id)),
            epochs,
            compare_and_swap: vec![],
        };
        let result=self.writer.command(&spec,||Ok(()),|tx| {
            let count=tx.execute("UPDATE mdl_budget_calls SET status='sent' WHERE operation_id=?1 AND status='reserved'",[id.to_string()])?;
            Ok(json!({"owns_send":count==1}))
        }).map_err(store)?;
        Ok(result.result["owns_send"].as_bool().unwrap_or(false))
    }
    /// `not_sent` is accepted only from the fixed transport when it can prove
    /// that no external request was made. Unknown failure charges the estimate.
    pub fn settle(
        &self,
        id: JobId,
        usage: Option<Usage>,
        not_sent: bool,
        epochs: Epochs,
    ) -> Result<(), BudgetError> {
        if not_sent && usage.is_some() {
            return Err(BudgetError::Invalid);
        }
        let value = json!([id, usage, not_sent]);
        let spec = CommandSpec {
            idempotency_key: format!("mdl:budget:settle:{id}"),
            input_hash: hash(&value),
            epochs,
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||Ok(()),|tx| {
            let (account,quote,reserved,status): (String,String,i64,String)=tx.query_row("SELECT account_id,quote_json,reserved_units,status FROM mdl_budget_calls WHERE operation_id=?1",[id.to_string()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
            if status!="reserved" && status!="sent" {return Err(StorageError::Conflict)}
            if status=="reserved" && !not_sent {return Err(StorageError::Rejected("not_sent_yet".into()))}
            let quote:BudgetQuote=serde_json::from_str(&quote).map_err(|_|StorageError::Rejected("budget_encoding".into()))?;
            let charge=if not_sent {0} else if let Some(u)=&usage {quote.price.units(u.input_tokens,u.output_tokens).map_err(|_|StorageError::Rejected("usage_invalid".into()))? as i64} else {reserved};
            let spent:i64=tx.query_row("SELECT spent FROM mdl_budget_accounts WHERE account_id=?1",[&account],|r|r.get(0))?;
            if reserved<0 || spent<0 || spent.checked_add(charge).is_none_or(|v|v>MAX_WIRE_INTEGER as i64) {return Err(StorageError::Rejected("usage_overflow".into()))}
            tx.execute("UPDATE mdl_budget_accounts SET reserved=reserved-?1,spent=spent+?2 WHERE account_id=?3",(reserved,charge,account))?;
            tx.execute("UPDATE mdl_budget_calls SET status='settled',charged_units=?1,estimated=?2,usage_json=?3 WHERE operation_id=?4",(charge,!not_sent && usage.is_none(),usage.as_ref().map(|u|serde_json::to_string(u).unwrap()),id.to_string()))?;
            Ok(json!({"charged_units":charge}))
        }).map_err(store)?;
        Ok(())
    }
}
