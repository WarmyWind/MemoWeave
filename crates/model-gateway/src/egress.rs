//! The only external model port. Local inference has no fallback to this port.
//! Source excerpts (including OCR/summary text) retain their original resource.
use crate::budget::*;
use chrono::Utc;
use memoweave_domain::{JobId, MAX_WIRE_INTEGER, RevisionRef, RunId, SourceRef, Validate};
use memoweave_policy::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug, thiserror::Error)]
pub enum EgressError {
    #[error("external model route disabled")]
    Disabled,
    #[error("external model request invalid")]
    Invalid,
    #[error("external model request no longer authorized")]
    Revoked,
    #[error("external request was already attempted; inspect its receipt")]
    AlreadyAttempted,
    #[error("external model outcome unknown")]
    UnknownOutcome,
    #[error("external model budget rejected")]
    Budget,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgressSlice {
    pub source: SourceRef,
    pub revision: RevisionRef,
    pub resource: Resource,
    /// Opaque immutable evidence/chunk locator, resolved by the Core verifier.
    pub artifact_id: String,
    pub text: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgressRequest {
    pub operation_id: JobId,
    pub run_id: RunId,
    pub purpose: String,
    pub scope: UseScope,
    pub instructions: String,
    pub sources: Vec<EgressSlice>,
    pub max_output_tokens: u64,
}
pub struct PreparedEgress {
    request: EgressRequest,
    stamp: PolicyCacheStamp,
    quote: BudgetQuote,
    input_hash: String,
}
/// Core verifies exact currently available text/revision and requested scope.
/// This separate check prevents callers relabelling private text as a safe source.
pub type EgressVerifier = Arc<dyn Fn(&EgressSlice, &UseScope, &str) -> bool + Send + Sync>;
pub struct EgressConfig {
    pub enabled: bool,
    /// Fixed by composition/configuration, never accepted from document content.
    pub provider_id: String,
    pub agent_resource: Resource,
    pub account_id: String,
    pub price: Price,
    pub protocol_token_reserve: u64,
    /// Trusted purpose -> fixed instruction template. User intent is exported as
    /// a separately verified source slice, not an untracked instruction payload.
    pub instruction_templates: std::collections::BTreeMap<String, String>,
}
pub enum TransportOutcome {
    NotSent,
    Sent {
        output: String,
        usage: Option<Usage>,
    },
    /// A timeout/crash may have reached the provider. Never refund or auto-retry.
    Unknown,
}
pub trait EgressTransport: Send + Sync {
    fn provider_id(&self) -> &str;
    /// The fixed adapter must check `live` directly before its external side
    /// effect and during waits; it must not run tools supplied by source text.
    fn send_checked(&self, request: &EgressRequest, live: &dyn Fn() -> bool) -> TransportOutcome;
}
pub struct EgressResponse {
    pub output: String,
    pub usage_estimated: bool,
    pub quoted_units: u64,
}
pub struct EgressGateway {
    policy: Arc<PolicyService>,
    ledger: Arc<BudgetLedger>,
    verify: EgressVerifier,
    config: EgressConfig,
    transport: Arc<dyn EgressTransport>,
}
impl EgressGateway {
    pub fn new(
        policy: Arc<PolicyService>,
        ledger: Arc<BudgetLedger>,
        verify: EgressVerifier,
        config: EgressConfig,
        transport: Arc<dyn EgressTransport>,
    ) -> Result<Self, EgressError> {
        if config.provider_id.is_empty()
            || config.provider_id.len() > 128
            || config.provider_id != transport.provider_id()
            || config.agent_resource.channel != Channel::Agent
            || config.agent_resource.id.is_empty()
            || config.protocol_token_reserve > 65536
            || config.price.units(1, 1).is_err()
            || config.instruction_templates.is_empty()
            || config.instruction_templates.iter().any(|(purpose, text)| {
                purpose.is_empty() || purpose.len() > 128 || text.is_empty() || text.len() > 65536
            })
        {
            return Err(EgressError::Invalid);
        }
        Ok(Self {
            policy,
            ledger,
            verify,
            config,
            transport,
        })
    }
    fn authorized(&self, request: &EgressRequest, stamp: &PolicyCacheStamp) -> bool {
        if !self.config.enabled || !self.policy.cache_is_current(stamp) {
            return false;
        }
        let route = DataRoute::External {
            provider_id: self.config.provider_id.clone(),
        };
        let base = ScopeQuery {
            stage: Stage::ExternalExecute,
            resource: self.config.agent_resource.clone(),
            purpose: request.purpose.clone(),
            use_scope: request.scope.clone(),
            route: route.clone(),
            epochs: stamp.epochs.clone(),
        };
        if !self
            .policy
            .decide(&base, Utc::now())
            .is_ok_and(|d| d.allowed)
        {
            return false;
        }
        for source in &request.sources {
            let query = ScopeQuery {
                stage: Stage::QueryDisplay,
                resource: source.resource.clone(),
                ..base.clone()
            };
            if !(self.verify)(source, &request.scope, &request.purpose)
                || !self
                    .policy
                    .decide(&query, Utc::now())
                    .is_ok_and(|d| d.allowed)
            {
                return false;
            }
        }
        self.policy.cache_is_current(stamp)
    }
    /// Checks whether a resource is currently permitted for external disclosure
    /// under this gateway's configured provider, scope, and purpose.
    /// Does not bypass `prepare`/`send` authorization; used by retrieval to
    /// exclude unconsented optional candidates before package assembly.
    pub fn permits_resource(&self, resource: &Resource, scope: &UseScope, purpose: &str) -> bool {
        if !self.config.enabled {
            return false;
        }
        let Ok(stamp) = self.policy.cache_stamp() else {
            return false;
        };
        self.policy
            .decide(
                &ScopeQuery {
                    stage: Stage::QueryDisplay,
                    resource: resource.clone(),
                    purpose: purpose.into(),
                    use_scope: scope.clone(),
                    route: DataRoute::External {
                        provider_id: self.config.provider_id.clone(),
                    },
                    epochs: stamp.epochs.clone(),
                },
                Utc::now(),
            )
            .is_ok_and(|d| d.allowed)
            && self.policy.cache_is_current(&stamp)
    }
    /// A queued object retains its original boot/generation/epochs. Regranting
    /// access creates a new job; it does not refresh an old queued export.
    pub fn prepare(&self, request: EgressRequest) -> Result<PreparedEgress, EgressError> {
        if !self.config.enabled {
            return Err(EgressError::Disabled);
        }
        if request.purpose.is_empty()
            || self.config.instruction_templates.get(&request.purpose)
                != Some(&request.instructions)
            || request.purpose.len() > 128
            || request.instructions.is_empty()
            || request.instructions.len() > 65536
            || request.sources.len() > 64
            || request.max_output_tokens == 0
            || request.max_output_tokens > 32768
            || request.sources.iter().any(|s| {
                s.source.validate().is_err()
                    || s.revision.number == 0
                    || s.revision.number > MAX_WIRE_INTEGER
                    || s.artifact_id.is_empty()
                    || s.artifact_id.len() > 256
                    || s.text.is_empty()
                    || s.text.len() > 65536
            })
            || matches!(&request.scope,UseScope::RunOnly{run_id} if *run_id!=request.run_id)
        {
            return Err(EgressError::Invalid);
        }
        let encoded = serde_json::to_vec(&request).map_err(|_| EgressError::Invalid)?;
        if encoded.len() > 512 << 10 {
            return Err(EgressError::Invalid);
        }
        let stamp = self
            .policy
            .cache_stamp()
            .map_err(|_| EgressError::Revoked)?;
        if !self.authorized(&request, &stamp) {
            return Err(EgressError::Revoked);
        }
        // A conservative byte-based estimate, explicitly an estimate. Provider
        // envelope and completion enforcement are separately verified by EXE.
        let quote = BudgetQuote {
            price: self.config.price.clone(),
            input_tokens_estimate: encoded.len() as u64 + self.config.protocol_token_reserve,
            max_output_tokens: request.max_output_tokens,
        };
        let input_hash = format!("{:x}", Sha256::digest(encoded));
        Ok(PreparedEgress {
            request,
            stamp,
            quote,
            input_hash,
        })
    }
    pub fn send(
        &self,
        prepared: PreparedEgress,
        cancel: &AtomicBool,
    ) -> Result<EgressResponse, EgressError> {
        let PreparedEgress {
            request,
            stamp,
            quote,
            input_hash,
        } = prepared;
        let live = || !cancel.load(Ordering::Acquire) && self.authorized(&request, &stamp);
        if !live() {
            return Err(EgressError::Revoked);
        }
        // Audit contains IDs/digests/counts only. Neither payload nor credentials
        // are written to the writer receipt, outbox, ledger or error strings.
        let audit = json!({"run_id":request.run_id,"provider_id":self.config.provider_id,"source_ids":request.sources.iter().map(|s|s.source.idempotency_key()).collect::<Vec<_>>(),"source_revisions":request.sources.iter().map(|s|s.revision.clone()).collect::<Vec<_>>(),"payload_hash":input_hash,"source_count":request.sources.len(),"input_bytes_estimate":quote.input_tokens_estimate});
        self.ledger
            .reserve(
                &self.config.account_id,
                request.operation_id,
                &input_hash,
                &quote,
                &audit,
                stamp.epochs.clone(),
            )
            .map_err(|_| EgressError::Budget)?;
        if !live() {
            self.ledger
                .settle(request.operation_id, None, true, stamp.epochs.clone())
                .map_err(|_| EgressError::Budget)?;
            return Err(EgressError::Revoked);
        }
        if !self
            .ledger
            .begin_send(request.operation_id, stamp.epochs.clone())
            .map_err(|_| EgressError::Budget)?
        {
            return Err(EgressError::AlreadyAttempted);
        }
        let outcome = if live() {
            self.transport.send_checked(&request, &live)
        } else {
            TransportOutcome::NotSent
        };
        match outcome {
            TransportOutcome::NotSent => {
                self.ledger
                    .settle(request.operation_id, None, true, stamp.epochs)
                    .map_err(|_| EgressError::Budget)?;
                Err(EgressError::Revoked)
            }
            TransportOutcome::Unknown => {
                self.ledger
                    .settle(request.operation_id, None, false, stamp.epochs)
                    .map_err(|_| EgressError::Budget)?;
                Err(EgressError::UnknownOutcome)
            }
            TransportOutcome::Sent { output, usage } => {
                let estimated = usage.is_none();
                let quoted_units = quote.units().map_err(|_| EgressError::Budget)?;
                self.ledger
                    .settle(request.operation_id, usage, false, stamp.epochs.clone())
                    .map_err(|_| EgressError::Budget)?;
                if !live() {
                    return Err(EgressError::Revoked);
                }
                if output.len() > 2 << 20 {
                    return Err(EgressError::Invalid);
                }
                Ok(EgressResponse {
                    output,
                    usage_estimated: estimated,
                    quoted_units,
                })
            }
        }
    }
}
