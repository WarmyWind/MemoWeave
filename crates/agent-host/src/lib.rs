//! Trusted Core tool catalog and one-use execution broker for Pi/other hosts.
//! Workers can request tools; they cannot construct an execution permission.
pub mod pi_process;
pub mod skills;
use memoweave_domain::{Epochs, RunId};
use memoweave_policy::{Resource, session_permissions::*};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ToolError {
    #[error("tool_denied")]
    Denied,
    #[error("invalid_tool_arguments")]
    Invalid,
    #[error("tool_unavailable")]
    Unavailable,
    #[error("tool_approval_stale")]
    Stale,
    #[error("tool_not_approved")]
    NotApproved,
}
#[derive(Clone)]
pub enum ParameterKind {
    Query,
    NewTextFile,
    OpaqueId,
    /// Business-owned closed schema/validator. AGT does not depend on its owner.
    Structured {
        schema: Value,
        validate: Arc<dyn Fn(&Value) -> bool + Send + Sync>,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    query: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewTextFile {
    name: String,
    text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpaqueId {
    id: RunId,
}
fn safe_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 128
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        || name == "."
        || name == ".."
        || name.ends_with(['.', ' '])
    {
        return false;
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
impl ParameterKind {
    fn validate(&self, value: &Value) -> Result<(), ToolError> {
        if serde_json::to_vec(value)
            .map_err(|_| ToolError::Invalid)?
            .len()
            > 65536
        {
            return Err(ToolError::Invalid);
        }
        let valid = match self {
            Self::Query => serde_json::from_value::<Query>(value.clone())
                .is_ok_and(|v| !v.query.trim().is_empty() && v.query.len() <= 8192),
            Self::NewTextFile => serde_json::from_value::<NewTextFile>(value.clone())
                .is_ok_and(|v| safe_name(&v.name) && v.text.len() <= 60000),
            Self::OpaqueId => serde_json::from_value::<OpaqueId>(value.clone())
                .is_ok_and(|v| !v.id.to_string().is_empty()),
            Self::Structured { validate, .. } => validate(value),
        };
        if valid {
            Ok(())
        } else {
            Err(ToolError::Invalid)
        }
    }
    fn schema(&self) -> Value {
        if let Self::Structured { schema, .. } = self {
            return schema.clone();
        }
        let (properties, required) = match self {
            Self::Query => (
                json!({"query":{"type":"string","minLength":1,"maxLength":8192}}),
                vec!["query"],
            ),
            Self::NewTextFile => (
                json!({"name":{"type":"string","minLength":1,"maxLength":128},"text":{"type":"string","maxLength":60000}}),
                vec!["name", "text"],
            ),
            Self::OpaqueId => (json!({"id":{"type":"string","format":"uuid"}}), vec!["id"]),
            Self::Structured { .. } => unreachable!("handled above"),
        };
        json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
    }
}
pub type Authority = Arc<dyn Fn() -> Option<Epochs> + Send + Sync>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolAuthorizationPhase { Prepare, Continue }
pub type ToolAuthorizer = Arc<dyn Fn(&Value, &Epochs, ToolAuthorizationPhase) -> bool + Send + Sync>;
pub type ToolImpactResolver = Arc<dyn Fn(&Value) -> ToolImpact + Send + Sync>;
pub type ToolExecutor =
    Arc<dyn Fn(&Value, &dyn Fn() -> bool) -> Result<Value, ToolError> + Send + Sync>;
pub struct ToolRegistration {
    pub name: String,
    pub description: String,
    pub parameters: ParameterKind,
    /// Bound by trusted Core, never taken from the model's JSON arguments.
    pub impact: ToolImpact,
    pub resource: Resource,
    pub authorize: ToolAuthorizer,
    /// Side-effect adapters must recheck `live` at their real commit boundary.
    pub execute: ToolExecutor,
}
#[derive(Debug, Clone, Serialize)]
pub struct PreparedTool {
    pub ticket: RunId,
    pub call: RunId,
    pub tool: String,
    pub impact: ToolImpact,
    pub parameters_sha256: String,
    pub needs_approval: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct ToolApprovalDetails {
    pub ticket: RunId,
    pub tool: String,
    pub impact: ToolImpact,
    pub parameters_sha256: String,
    pub name: Option<String>,
    pub preview: Option<String>,
    pub expires_ms: u64,
    /// Core-only context for a business-owned approval preview, never approval
    /// supplied by a model. Serialized UI views remain the consumer's responsibility.
    #[serde(skip)]
    pub arguments: Value,
}
struct Pending {
    epochs: Epochs,
    session: RunId,
    arguments: Value,
    intent: ToolIntent,
    expires_ms: u64,
}
struct State {
    sessions: BTreeMap<RunId, SessionPermissions>,
    pending: BTreeMap<RunId, Pending>,
}
pub struct ToolBroker {
    tools: BTreeMap<String, ToolRegistration>,
    impact_resolvers: BTreeMap<String, ToolImpactResolver>,
    authority: Authority,
    state: Mutex<State>,
}
impl ToolBroker {
    pub fn new(tools: Vec<ToolRegistration>, authority: Authority) -> Result<Self, ToolError> {
        if tools.is_empty() || tools.len() > 48 {
            return Err(ToolError::Invalid);
        }
        let mut map = BTreeMap::new();
        for t in tools {
            if !t
                .name
                .bytes()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase())
                || t.name.len() > 64
                || !t
                    .name
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
                || t.description.len() > 2048
                || map.contains_key(&t.name)
            {
                return Err(ToolError::Invalid);
            }
            map.insert(t.name.clone(), t);
        }
        Ok(Self {
            tools: map,
            impact_resolvers: BTreeMap::new(),
            authority,
            state: Mutex::new(State {
                sessions: BTreeMap::new(),
                pending: BTreeMap::new(),
            }),
        })
    }
    /// Optional per-argument impact classifier (trusted Core only; never from model args).
    pub fn with_impact_resolver(
        mut self,
        name: impl Into<String>,
        resolver: ToolImpactResolver,
    ) -> Self {
        let key = name.into();
        if self.tools.contains_key(&key) {
            self.impact_resolvers.insert(key, resolver);
        }
        self
    }
    pub fn descriptors(&self) -> Value {
        Value::Array(self.tools.values().map(|t|json!({"name":t.name,"description":t.description,"parameters":t.parameters.schema()})).collect())
    }
    pub fn open_session(
        &self,
        session: RunId,
        resources: BTreeSet<Resource>,
        backend: BackendToolControl,
    ) -> Result<(), ToolError> {
        let epochs = (self.authority)().ok_or(ToolError::Denied)?;
        let known: BTreeSet<_> = self.tools.values().map(|t| t.resource.clone()).collect();
        if !resources.is_subset(&known) {
            return Err(ToolError::Denied);
        }
        let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        if state.sessions.len() >= 64 || state.sessions.contains_key(&session) {
            return Err(ToolError::Invalid);
        }
        state.sessions.insert(
            session,
            SessionPermissions::new(session, epochs, resources, backend)
                .map_err(|_| ToolError::Invalid)?,
        );
        Ok(())
    }
    pub fn change_mode(
        &self,
        session: RunId,
        expected: u64,
        mode: SessionMode,
        backend_enforces: bool,
    ) -> Result<u64, ToolError> {
        if !backend_enforces {
            return Err(ToolError::Denied);
        }
        let epochs = (self.authority)().ok_or(ToolError::Denied)?;
        let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        let m = state.sessions.get_mut(&session).ok_or(ToolError::Denied)?;
        let resources = self
            .tools
            .values()
            .map(|t| t.resource.clone())
            .filter(|r| {
                // Never expand resources during a mode-only change.
                // SessionPermissions exposes its exact scope through this test.
                m.contains_resource(r)
            })
            .collect();
        m.change(expected, mode, epochs, resources).map_err(|e| {
            if e == SessionError::Denied {
                ToolError::Denied
            } else {
                ToolError::Stale
            }
        })?;
        let revision = m.revision();
        state.pending.retain(|_, p| p.session != session);
        Ok(revision)
    }
    pub fn prepare(
        &self,
        session: RunId,
        call: RunId,
        name: &str,
        arguments: Value,
        now: u64,
    ) -> Result<PreparedTool, ToolError> {
        let tool = self.tools.get(name).ok_or(ToolError::Denied)?;
        tool.parameters.validate(&arguments)?;
        let epochs = (self.authority)().ok_or(ToolError::Denied)?;
        if !(tool.authorize)(&arguments, &epochs, ToolAuthorizationPhase::Prepare) {
            return Err(ToolError::Denied);
        }
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&arguments).map_err(|_| ToolError::Invalid)?)
        );
        let effective_impact = self
            .impact_resolvers
            .get(name)
            .map(|resolver| resolver(&arguments))
            .unwrap_or(tool.impact);
        let intent = ToolIntent {
            call,
            tool: name.into(),
            parameters_sha256: digest.clone(),
            resource: tool.resource.clone(),
            impact: effective_impact,
        };
        let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        state.pending.retain(|_, p| p.expires_ms > now);
        if state.pending.len() >= 512 {
            return Err(ToolError::Unavailable);
        }
        let m = state.sessions.get_mut(&session).ok_or(ToolError::Denied)?;
        let decision = m
            .request(intent.clone(), now, &epochs, true, true)
            .map_err(|e| {
                if e == SessionError::Denied {
                    ToolError::Denied
                } else {
                    ToolError::Stale
                }
            })?;
        let (ticket, needs_approval) = match decision {
            SessionDecision::Approved { ticket } => (ticket, false),
            SessionDecision::Ask { ticket } => (ticket, true),
        };
        state.pending.insert(
            ticket,
            Pending {
                epochs: epochs.clone(),
                session,
                arguments,
                intent,
                expires_ms: now.saturating_add(60000),
            },
        );
        Ok(PreparedTool {
            ticket,
            call,
            tool: name.into(),
            impact: effective_impact,
            parameters_sha256: digest,
            needs_approval,
        })
    }
    /// Only the explicit native user-action adapter calls this method.
    pub fn approval_details(
        &self,
        session: RunId,
        ticket: RunId,
        now: u64,
    ) -> Result<ToolApprovalDetails, ToolError> {
        let epochs = (self.authority)().ok_or(ToolError::Denied)?;
        let state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        let p = state.pending.get(&ticket).ok_or(ToolError::Stale)?;
        if p.session != session
            || p.epochs != epochs
            || p.expires_ms <= now
            || !(self.tools[&p.intent.tool].authorize)(&p.arguments, &epochs, ToolAuthorizationPhase::Prepare)
        {
            return Err(ToolError::Stale);
        }
        Ok(ToolApprovalDetails {
            ticket,
            tool: p.intent.tool.clone(),
            impact: p.intent.impact,
            parameters_sha256: p.intent.parameters_sha256.clone(),
            name: p.arguments["name"].as_str().map(str::to_string),
            preview: p.arguments["text"].as_str().map(str::to_string),
            expires_ms: p.expires_ms,
            arguments: p.arguments.clone(),
        })
    }
    /// Only the explicit native user-action adapter calls this method.
    pub fn confirm(&self, session: RunId, ticket: RunId, now: u64) -> Result<(), ToolError> {
        let epochs = (self.authority)().ok_or(ToolError::Denied)?;
        let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        let p = state.pending.get(&ticket).ok_or(ToolError::Stale)?;
        if p.session != session || !(self.tools[&p.intent.tool].authorize)(&p.arguments, &epochs, ToolAuthorizationPhase::Prepare) {
            return Err(ToolError::Denied);
        }
        state
            .sessions
            .get_mut(&session)
            .ok_or(ToolError::Denied)?
            .confirm(ticket, now, &epochs)
            .map_err(|_| ToolError::Stale)
    }
    pub fn execute(
        &self,
        session: RunId,
        ticket: RunId,
        now: u64,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Value, ToolError> {
        let epochs = (self.authority)().ok_or(ToolError::Denied)?;
        let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        let pending = state.pending.remove(&ticket).ok_or(ToolError::Stale)?;
        if pending.session != session {
            return Err(ToolError::Denied);
        }
        let tool = &self.tools[&pending.intent.tool];
        let allowed = !cancel() && (tool.authorize)(&pending.arguments, &epochs, ToolAuthorizationPhase::Prepare);
        let permissions = state.sessions.get_mut(&session).ok_or(ToolError::Denied)?;
        let revision = permissions.revision();
        permissions
            .consume(ticket, session, &pending.intent, now, &epochs, allowed)
            .map_err(|e| {
                if e == SessionError::Pending {
                    ToolError::NotApproved
                } else {
                    ToolError::Denied
                }
            })?;
        drop(state);
        let live = || {
            !cancel()
                && (self.authority)().as_ref() == Some(&epochs)
                && (tool.authorize)(&pending.arguments, &epochs, ToolAuthorizationPhase::Continue)
                && self.state.lock().is_ok_and(|state| {
                    state
                        .sessions
                        .get(&session)
                        .is_some_and(|m| m.revision() == revision)
                })
        };
        if !live() {
            return Err(ToolError::Denied);
        }
        let result = (tool.execute)(&pending.arguments, &live)?;
        if !live() {
            return Err(ToolError::Denied);
        }
        if serde_json::to_vec(&result)
            .map_err(|_| ToolError::Invalid)?
            .len()
            > 65536
        {
            return Err(ToolError::Invalid);
        }
        Ok(result)
    }
    pub fn close_session(&self, session: RunId) -> Result<(), ToolError> {
        let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        if let Some(mut m) = state.sessions.remove(&session) {
            m.cancel();
        }
        state.pending.retain(|_, p| p.session != session);
        Ok(())
    }
}
