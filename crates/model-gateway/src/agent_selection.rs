//! Agent preference contains metadata, never model credentials or data grants.
use memoweave_domain::MAX_WIRE_INTEGER;
use memoweave_storage::ProtectedDocument;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

pub(crate) fn parse_semver(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.split('.');
    let (Some(maj), Some(min), Some(pat), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    Some((
        maj.parse::<u32>().ok()?,
        min.parse::<u32>().ok()?,
        pat.parse::<u32>().ok()?,
    ))
}
pub(crate) fn supported_codex_version(version: &str) -> bool {
    parse_semver(version).is_some_and(|(maj, min, _)| maj == 0 && min >= 167)
}
pub(crate) fn supported_agy_version(version: &str) -> bool {
    parse_semver(version).is_some_and(|(maj, _, _)| maj >= 1)
}
fn parse_semver_relaxed(version: &str) -> Option<(u32, u32, u32)> {
    parse_semver(version.split(['-', '+']).next()?)
}
pub(crate) fn supported_pi_version(version: &str) -> bool {
    parse_semver_relaxed(version).is_some_and(|(maj, min, _)| maj >= 1 || min >= 50)
}
pub(crate) fn supported_hermes_version(version: &str) -> bool {
    parse_semver_relaxed(version).is_some_and(|(maj, _, _)| maj >= 1)
}
pub fn valid_reasoning_level(value: &str) -> bool {
    matches!(
        value,
        "off" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
    )
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodexBinding {
    pub executable: String,
    pub executable_sha256: String,
    pub harness_version: String,
    pub protocol_sha256: String,
    pub configuration_sha256: String,
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
}
impl CodexBinding {
    fn validate_common(&self, allowed_exts: &[&str]) -> Result<(), SelectionError> {
        let digest = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        let lower_exe = self.executable.to_ascii_lowercase();
        if !std::path::Path::new(&self.executable).is_absolute()
            || self.executable.starts_with("\\\\")
            || self.executable.len() > 32768
            || !allowed_exts.iter().any(|ext| lower_exe.ends_with(ext))
            || self.executable.chars().any(char::is_control)
            || ![
                &self.executable_sha256,
                &self.protocol_sha256,
                &self.configuration_sha256,
            ]
            .into_iter()
            .all(|s| digest(s))
            || [&self.provider, &self.model]
                .into_iter()
                .any(|s| s.is_empty() || s.len() > 256 || s.chars().any(char::is_control))
            || self
                .reasoning
                .as_deref()
                .is_some_and(|r| !valid_reasoning_level(r))
        {
            return Err(SelectionError::Invalid);
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<(), SelectionError> {
        self.validate_common(&[".exe"])?;
        if !supported_codex_version(&self.harness_version) {
            return Err(SelectionError::Invalid);
        }
        Ok(())
    }
    pub fn validate_agy(&self) -> Result<(), SelectionError> {
        self.validate_common(&[".exe"])?;
        if !supported_agy_version(&self.harness_version) {
            return Err(SelectionError::Invalid);
        }
        Ok(())
    }
    pub fn validate_pi(&self) -> Result<(), SelectionError> {
        self.validate_common(&[".js", ".cmd", ".mjs", ".cjs", ".exe"])?;
        if !supported_pi_version(&self.harness_version) {
            return Err(SelectionError::Invalid);
        }
        Ok(())
    }
    pub fn validate_hermes(&self) -> Result<(), SelectionError> {
        self.validate_common(&[".exe"])?;
        if !supported_hermes_version(&self.harness_version) {
            return Err(SelectionError::Invalid);
        }
        Ok(())
    }
    pub fn validate_for(&self, harness_id: &str) -> Result<(), SelectionError> {
        match harness_id {
            "codex" => self.validate(),
            "agy" => self.validate_agy(),
            "pi" => self.validate_pi(),
            "hermes" => self.validate_hermes(),
            _ => Err(SelectionError::Invalid),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentChoice {
    BuiltinPi {},
    Codex { binding: CodexBinding },
    Agy { binding: CodexBinding },
    Pi { binding: CodexBinding },
    Hermes { binding: CodexBinding },
}
impl AgentChoice {
    pub fn is_pi(&self) -> bool {
        matches!(self, Self::BuiltinPi { .. })
    }
    pub fn harness_id(&self) -> Option<&'static str> {
        match self {
            Self::BuiltinPi {} => None,
            Self::Codex { .. } => Some("codex"),
            Self::Agy { .. } => Some("agy"),
            Self::Pi { .. } => Some("pi"),
            Self::Hermes { .. } => Some("hermes"),
        }
    }
    pub fn external_binding(&self) -> Option<(&'static str, &CodexBinding)> {
        match self {
            Self::BuiltinPi {} => None,
            Self::Codex { binding } => Some(("codex", binding)),
            Self::Agy { binding } => Some(("agy", binding)),
            Self::Pi { binding } => Some(("pi", binding)),
            Self::Hermes { binding } => Some(("hermes", binding)),
        }
    }
    pub fn from_external(harness_id: &str, binding: CodexBinding) -> Option<Self> {
        match harness_id {
            "codex" => Some(Self::Codex { binding }),
            "agy" => Some(Self::Agy { binding }),
            "pi" => Some(Self::Pi { binding }),
            "hermes" => Some(Self::Hermes { binding }),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSelection {
    pub schema_version: u32,
    pub revision: u64,
    pub choice: AgentChoice,
}
impl AgentSelection {
    fn validate(&self) -> Result<(), SelectionError> {
        if self.schema_version != 1 || self.revision == 0 || self.revision > MAX_WIRE_INTEGER {
            return Err(SelectionError::Invalid);
        }
        match &self.choice {
            AgentChoice::BuiltinPi {} => {}
            AgentChoice::Codex { binding } => binding.validate()?,
            AgentChoice::Agy { binding } => binding.validate_agy()?,
            AgentChoice::Pi { binding } => binding.validate_pi()?,
            AgentChoice::Hermes { binding } => binding.validate_hermes()?,
        }
        Ok(())
    }
}
#[derive(Debug, thiserror::Error)]
pub enum SelectionError {
    #[error("agent_selection_invalid")]
    Invalid,
    #[error("agent_selection_changed")]
    Changed,
    #[error("agent_selection_unavailable")]
    Unavailable,
}
pub struct AgentSelectionStore {
    document: ProtectedDocument,
    state: Mutex<AgentSelection>,
}
impl AgentSelectionStore {
    pub fn open(document: ProtectedDocument) -> Result<Self, SelectionError> {
        let saved = document.read().map_err(|_| SelectionError::Unavailable)?;
        let state = match saved {
            Some(raw) if raw.len() <= 65536 => serde_json::from_slice::<AgentSelection>(&raw)
                .map_err(|_| SelectionError::Unavailable)?,
            Some(_) => return Err(SelectionError::Unavailable),
            None => AgentSelection {
                schema_version: 1,
                revision: 1,
                choice: AgentChoice::BuiltinPi {},
            },
        };
        state.validate()?;
        Ok(Self {
            document,
            state: Mutex::new(state),
        })
    }
    pub fn snapshot(&self) -> Result<AgentSelection, SelectionError> {
        Ok(self
            .state
            .lock()
            .map_err(|_| SelectionError::Unavailable)?
            .clone())
    }
    pub fn save(
        &self,
        expected: u64,
        choice: AgentChoice,
    ) -> Result<AgentSelection, SelectionError> {
        let mut state = self.state.lock().map_err(|_| SelectionError::Unavailable)?;
        if state.revision != expected || expected >= MAX_WIRE_INTEGER {
            return Err(SelectionError::Changed);
        }
        let next = AgentSelection {
            schema_version: 1,
            revision: expected + 1,
            choice,
        };
        next.validate()?;
        self.document
            .write(&serde_json::to_vec(&next).map_err(|_| SelectionError::Unavailable)?)
            .map_err(|_| SelectionError::Unavailable)?;
        *state = next.clone();
        Ok(next)
    }
    pub fn is_current(&self, revision: u64) -> bool {
        self.snapshot().is_ok_and(|s| s.revision == revision)
    }
}
