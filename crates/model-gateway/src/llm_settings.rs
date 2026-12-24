//! Pi configuration is not permission to send memory, files or background work.
use memoweave_domain::MAX_WIRE_INTEGER;
use memoweave_storage::ProtectedDocument;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, io::Write, sync::Mutex};
use zeroize::Zeroizing;

pub const OFFICIAL_PROVIDERS: &[&str] = &[
    "amazon-bedrock",
    "ant-ling",
    "anthropic",
    "azure",
    "baseten",
    "cerebras",
    "cloudflare-ai-gateway",
    "cloudflare-workers-ai",
    "deepseek",
    "fireworks",
    "github-copilot",
    "google",
    "google-ai-ultra",
    "google-vertex",
    "groq",
    "huggingface",
    "kimi-coding",
    "meta",
    "minimax",
    "minimax-cn",
    "mistral",
    "moonshotai",
    "moonshotai-cn",
    "nvidia",
    "openai",
    "openai-chatgpt",
    "openai-codex",
    "opencode",
    "opencode-go",
    "openrouter",
    "qwen-token-plan",
    "qwen-token-plan-cn",
    "qwen-token-plan-individual",
    "qwen-token-plan-individual-cn",
    "radius",
    "together",
    "typesafe",
    "vercel-ai-gateway",
    "xai",
    "xiaomi",
    "xiaomi-token-plan-ams",
    "xiaomi-token-plan-cn",
    "xiaomi-token-plan-sgp",
    "zai",
    "zai-coding-cn",
];

pub fn is_official_provider(id: &str) -> bool {
    OFFICIAL_PROVIDERS.contains(&id)
}

pub fn canonical_provider_id(id: &str) -> &str {
    if id == "openai-chatgpt" { "openai" } else { id }
}

pub fn normalize_auth_mode(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "api-key" | "api_key" => Some("api-key"),
        "oauth" => Some("oauth"),
        "gcloud" => Some("gcloud"),
        "adc" => Some("adc"),
        "service-account" | "service_account" => Some("service-account"),
        "default" => Some("default"),
        "profile" => Some("profile"),
        "access-key" | "access_key" => Some("access-key"),
        "bearer" => Some("bearer"),
        "none" => Some("none"),
        _ => None,
    }
}

pub fn normalize_proxy_mode(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Some("auto"),
        "custom" | "explicit" => Some("explicit"),
        "off" | "none" | "direct" => Some("off"),
        "env" => Some("env"),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum LlmProvider {
    #[default]
    OpenaiCompatible,
    AnthropicMessages,
    Official(String),
}
impl LlmProvider {
    pub fn as_str(&self) -> &str {
        match self {
            Self::OpenaiCompatible => "openai_compatible",
            Self::AnthropicMessages => "anthropic_messages",
            Self::Official(id) => id.as_str(),
        }
    }
    pub fn canonical_str(&self) -> &str {
        match self {
            Self::Official(id) => canonical_provider_id(id),
            _ => self.as_str(),
        }
    }
    pub fn is_official(&self) -> bool {
        matches!(self, Self::Official(_))
    }
}
impl Serialize for LlmProvider {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}
impl<'de> Deserialize<'de> for LlmProvider {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        match raw.as_str() {
            "openai_compatible" => Ok(Self::OpenaiCompatible),
            "anthropic_messages" => Ok(Self::AnthropicMessages),
            "openai_codex" => Err(serde::de::Error::custom("unsupported legacy provider openai_codex")),
            other if is_official_provider(other) => Ok(Self::Official(raw)),
            _ => Err(serde::de::Error::custom("unknown LLM provider")),
        }
    }
}
impl JsonSchema for LlmProvider {
    fn schema_name() -> String {
        "LlmProvider".into()
    }
    fn json_schema(generator: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
        String::json_schema(generator)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LlmRoute {
    Loopback,
    ExternalHttps,
}
fn default_route() -> LlmRoute {
    LlmRoute::ExternalHttps
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LlmChoice {
    pub provider: LlmProvider,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    pub model: String,
    #[serde(default = "default_route")]
    pub route: LlmRoute,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_account_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws_region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_image: Option<bool>,
}
impl Default for LlmChoice {
    fn default() -> Self {
        Self {
            provider: LlmProvider::OpenaiCompatible,
            endpoint: String::new(),
            base_url: None,
            model: String::new(),
            route: LlmRoute::Loopback,
            auth_mode: None,
            project: None,
            location: None,
            service_account_path: None,
            aws_region: None,
            aws_profile: None,
            proxy_mode: None,
            proxy_url: None,
            client_id: None,
            supports_image: None,
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderCredentialStatus {
    pub has_api_key: bool,
    pub has_client_secret: bool,
    pub has_oauth_credentials: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_account_label: Option<String>,
    pub has_aws_access_key: bool,
    pub has_aws_session_token: bool,
    pub has_aws_bearer_token: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LlmSettings {
    pub revision: u64,
    pub choice: Option<LlmChoice>,
    pub has_credential: bool,
    #[serde(default)]
    pub has_api_key: bool,
    #[serde(default)]
    pub has_client_secret: bool,
    #[serde(default)]
    pub has_oauth_credentials: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_account_label: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub provider_credentials: BTreeMap<String, ProviderCredentialStatus>,
}
#[derive(Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CredentialChange {
    #[default]
    Keep,
    Clear,
    Replace { secret: String },
}
impl std::fmt::Debug for CredentialChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Keep => "Keep",
            Self::Clear => "Clear",
            Self::Replace { .. } => "Replace([redacted])",
        })
    }
}
#[derive(Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderSecretChanges {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<CredentialChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<CredentialChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws_access_key_id: Option<CredentialChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws_secret_access_key: Option<CredentialChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws_session_token: Option<CredentialChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws_bearer_token: Option<CredentialChange>,
}
impl std::fmt::Debug for ProviderSecretChanges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderSecretChanges")
            .field("api_key", &self.api_key)
            .field("client_secret", &self.client_secret)
            .field("aws_access_key_id", &self.aws_access_key_id)
            .field("aws_secret_access_key", &self.aws_secret_access_key)
            .field("aws_session_token", &self.aws_session_token)
            .field("aws_bearer_token", &self.aws_bearer_token)
            .finish()
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LlmSettingsError {
    #[error("invalid LLM configuration")]
    Invalid,
    #[error("LLM configuration changed")]
    Changed,
    #[error("LLM configuration unavailable")]
    Unavailable,
}
type Result<T> = std::result::Result<T, LlmSettingsError>;
// Never derive Debug or Serialize for the public store or a secret-bearing value.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredProviderSecrets {
    #[serde(default, with = "secret_serde", skip_serializing_if = "Option::is_none")]
    api_key: Option<Zeroizing<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api_key_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_id: Option<String>,
    #[serde(default, with = "secret_serde", skip_serializing_if = "Option::is_none")]
    client_secret: Option<Zeroizing<String>>,
    #[serde(default, with = "secret_json_serde", skip_serializing_if = "Option::is_none")]
    oauth: Option<Zeroizing<String>>,
    #[serde(default, with = "secret_serde", skip_serializing_if = "Option::is_none")]
    aws_access_key_id: Option<Zeroizing<String>>,
    #[serde(default, with = "secret_serde", skip_serializing_if = "Option::is_none")]
    aws_secret_access_key: Option<Zeroizing<String>>,
    #[serde(default, with = "secret_serde", skip_serializing_if = "Option::is_none")]
    aws_session_token: Option<Zeroizing<String>>,
    #[serde(default, with = "secret_serde", skip_serializing_if = "Option::is_none")]
    aws_bearer_token: Option<Zeroizing<String>>,
}
impl StoredProviderSecrets {
    fn is_empty(&self) -> bool {
        self.api_key.is_none()
            && self.client_id.is_none()
            && self.client_secret.is_none()
            && self.oauth.is_none()
            && self.aws_access_key_id.is_none()
            && self.aws_secret_access_key.is_none()
            && self.aws_session_token.is_none()
            && self.aws_bearer_token.is_none()
    }
    fn status(&self) -> ProviderCredentialStatus {
        let (oauth_expires_at, oauth_account_label) = self
            .oauth
            .as_ref()
            .map(|s| oauth_metadata(s.as_str()))
            .unwrap_or((None, None));
        ProviderCredentialStatus {
            has_api_key: self.api_key.is_some(),
            has_client_secret: self.client_secret.is_some(),
            has_oauth_credentials: self.oauth.is_some(),
            oauth_expires_at,
            oauth_account_label,
            has_aws_access_key: self.aws_access_key_id.is_some()
                && self.aws_secret_access_key.is_some(),
            has_aws_session_token: self.aws_session_token.is_some(),
            has_aws_bearer_token: self.aws_bearer_token.is_some(),
            client_id: self.client_id.clone(),
        }
    }
    fn has_any_credential(&self) -> bool {
        self.api_key.is_some()
            || self.oauth.is_some()
            || (self.aws_access_key_id.is_some() && self.aws_secret_access_key.is_some())
            || self.aws_bearer_token.is_some()
    }
    fn validate(&self) -> Result<()> {
        for s in [
            &self.api_key,
            &self.client_secret,
            &self.aws_access_key_id,
            &self.aws_secret_access_key,
            &self.aws_session_token,
            &self.aws_bearer_token,
        ]
        .into_iter()
        .flatten()
        {
            check_secret_len(s, 8192)?;
        }
        if let Some(cid) = &self.client_id {
            check_opt_text(cid)?;
        }
        if let Some(oauth) = &self.oauth {
            check_oauth_json(oauth)?;
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    schema_version: u32,
    revision: u64,
    choice: Option<LlmChoice>,
    #[serde(with = "secret_serde")]
    secret: Option<Zeroizing<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    providers: BTreeMap<String, StoredProviderSecrets>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredDisk {
    schema_version: u32,
    revision: u64,
    choice: Option<Value>,
    #[serde(with = "secret_serde")]
    secret: Option<Zeroizing<String>>,
    #[serde(default)]
    follow_codex: bool,
    #[serde(default)]
    providers: BTreeMap<String, StoredProviderSecrets>,
}
mod secret_serde {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        value: &Option<Zeroizing<String>>,
        s: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        value.as_ref().map(|v| v.as_str()).serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> std::result::Result<Option<Zeroizing<String>>, D::Error> {
        Ok(Option::<String>::deserialize(d)?.map(Zeroizing::new))
    }
}
mod secret_json_serde {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        value: &Option<Zeroizing<String>>,
        s: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match value {
            None => s.serialize_none(),
            Some(raw) => {
                let v: Value =
                    serde_json::from_str(raw.as_str()).map_err(serde::ser::Error::custom)?;
                v.serialize(s)
            }
        }
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> std::result::Result<Option<Zeroizing<String>>, D::Error> {
        match Option::<Value>::deserialize(d)? {
            None => Ok(None),
            Some(v) if v.is_object() => {
                let raw = serde_json::to_string(&v).map_err(serde::de::Error::custom)?;
                Ok(Some(Zeroizing::new(raw)))
            }
            Some(_) => Err(serde::de::Error::custom("oauth credentials must be an object")),
        }
    }
}
fn oauth_metadata(raw: &str) -> (Option<u64>, Option<String>) {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
        return (None, None);
    };
    let expires = map.get("expires").and_then(Value::as_u64);
    let label = ["email", "login", "accountId", "account_id"]
        .into_iter()
        .find_map(|k| map.get(k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .map(str::to_owned);
    (expires, label)
}
pub struct LlmSettingsStore {
    document: ProtectedDocument,
    state: Mutex<Stored>,
}
fn check_secret_len(secret: &str, max_len: usize) -> Result<()> {
    if secret.is_empty() || secret.len() > max_len || secret.chars().any(char::is_control) {
        return Err(LlmSettingsError::Invalid);
    }
    Ok(())
}
fn check_opt_text(value: &str) -> Result<()> {
    if value.len() > 4096 || value.chars().any(char::is_control) {
        return Err(LlmSettingsError::Invalid);
    }
    Ok(())
}
fn check_oauth_json(raw: &str) -> Result<()> {
    if raw.is_empty() || raw.len() > 131_072 {
        return Err(LlmSettingsError::Invalid);
    }
    let parsed: Value = serde_json::from_str(raw).map_err(|_| LlmSettingsError::Invalid)?;
    if !parsed.is_object() {
        return Err(LlmSettingsError::Invalid);
    }
    Ok(())
}
pub fn valid_proxy_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(char::is_control) {
        return false;
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("http://{trimmed}")
    };
    let Ok(u) = url::Url::parse(&candidate) else {
        return false;
    };
    matches!(u.scheme(), "http" | "https") && u.host_str().is_some() && u.port() != Some(0)
}
fn valid_api_base_path(path: &str) -> bool {
    let trimmed = path.trim_end_matches('/');
    let Some(rest) = trimmed.strip_prefix('/') else {
        return false;
    };
    if rest.is_empty() || trimmed.contains("//") {
        return false;
    }
    rest.split('/').all(|segment| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
    })
}
fn endpoint_origin(raw: &str) -> String {
    url::Url::parse(raw)
        .ok()
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default()
}
fn bucket_key(choice: &LlmChoice) -> String {
    if choice.provider.is_official() {
        choice.provider.canonical_str().to_owned()
    } else {
        format!("{}@{}", choice.provider.as_str(), endpoint_origin(&choice.endpoint))
    }
}
impl LlmChoice {
    pub fn effective_endpoint(&self) -> Option<&str> {
        self.base_url
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| (!self.endpoint.is_empty()).then_some(self.endpoint.as_str()))
    }
    pub fn normalized_auth_mode(&self) -> Option<&'static str> {
        self.auth_mode
            .as_deref()
            .filter(|s| !s.is_empty())
            .and_then(normalize_auth_mode)
    }
    pub fn normalized_proxy_mode(&self) -> Option<&'static str> {
        self.proxy_mode
            .as_deref()
            .filter(|s| !s.is_empty())
            .and_then(normalize_proxy_mode)
    }
    pub fn uses_ambient_auth(&self) -> bool {
        if self.route == LlmRoute::Loopback {
            return true;
        }
        match self.provider.canonical_str() {
            "google-vertex" => !matches!(self.normalized_auth_mode(), Some("api-key")),
            "amazon-bedrock" => !matches!(self.normalized_auth_mode(), Some("access-key" | "bearer")),
            _ => false,
        }
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(pm) = self.proxy_mode.as_deref().filter(|s| !s.is_empty())
            && normalize_proxy_mode(pm).is_none()
        {
            return Err(LlmSettingsError::Invalid);
        }
        if let Some(pu) = self.proxy_url.as_deref().filter(|s| !s.is_empty())
            && !valid_proxy_url(pu)
        {
            return Err(LlmSettingsError::Invalid);
        }
        if let Some(am) = self.auth_mode.as_deref().filter(|s| !s.is_empty())
            && normalize_auth_mode(am).is_none()
        {
            return Err(LlmSettingsError::Invalid);
        }
        for opt in [
            &self.project,
            &self.location,
            &self.service_account_path,
            &self.aws_region,
            &self.aws_profile,
            &self.client_id,
        ]
        .into_iter()
        .flatten()
        {
            check_opt_text(opt)?;
        }
        match &self.provider {
            LlmProvider::OpenaiCompatible | LlmProvider::AnthropicMessages => {
                if self.model.trim() != self.model
                    || self.model.is_empty()
                    || self.model.len() > 128
                    || self.model.chars().any(char::is_control)
                    || self.endpoint.len() > 2048
                {
                    return Err(LlmSettingsError::Invalid);
                }
                let u = url::Url::parse(&self.endpoint).map_err(|_| LlmSettingsError::Invalid)?;
                if !u.username().is_empty()
                    || u.password().is_some()
                    || u.query().is_some()
                    || u.fragment().is_some()
                    || u.port() == Some(0)
                    || u.as_str().trim_end_matches('/') != self.endpoint.trim_end_matches('/')
                    || self.endpoint.contains('\\')
                {
                    return Err(LlmSettingsError::Invalid);
                }
                let local = matches!(u.host_str(), Some("127.0.0.1" | "[::1]"));
                match self.route {
                    LlmRoute::Loopback if u.scheme() != "http" || !local => {
                        return Err(LlmSettingsError::Invalid);
                    }
                    LlmRoute::ExternalHttps
                        if u.scheme() != "https" || local || u.host_str().is_none() =>
                    {
                        return Err(LlmSettingsError::Invalid);
                    }
                    _ => {}
                }
                match self.provider {
                    LlmProvider::OpenaiCompatible if !valid_api_base_path(u.path()) => {
                        return Err(LlmSettingsError::Invalid);
                    }
                    LlmProvider::AnthropicMessages
                        if !matches!(u.path(), "/" | "/v1" | "/v1/")
                            && !valid_api_base_path(u.path()) =>
                    {
                        return Err(LlmSettingsError::Invalid);
                    }
                    _ => Ok(()),
                }
            }
            LlmProvider::Official(id) => {
                if !is_official_provider(id)
                    || self.model.trim() != self.model
                    || self.model.is_empty()
                    || self.model.len() > 256
                    || self.model.chars().any(char::is_control)
                    || self.model.strip_prefix("chat:").unwrap_or(&self.model).trim().is_empty()
                {
                    return Err(LlmSettingsError::Invalid);
                }
                if let Some(ep) = self.effective_endpoint() {
                    if ep.len() > 2048 || ep.contains('\\') || ep.chars().any(char::is_control) {
                        return Err(LlmSettingsError::Invalid);
                    }
                    let u = url::Url::parse(ep).map_err(|_| LlmSettingsError::Invalid)?;
                    if !u.username().is_empty()
                        || u.password().is_some()
                        || u.query().is_some()
                        || u.fragment().is_some()
                        || u.port() == Some(0)
                    {
                        return Err(LlmSettingsError::Invalid);
                    }
                    let local = matches!(u.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
                    match self.route {
                        LlmRoute::Loopback if u.scheme() != "http" || !local => {
                            return Err(LlmSettingsError::Invalid);
                        }
                        LlmRoute::ExternalHttps
                            if u.scheme() != "https" || local || u.host_str().is_none() =>
                        {
                            return Err(LlmSettingsError::Invalid);
                        }
                        _ => {}
                    }
                }
                Ok(())
            }
        }
    }
}
impl Stored {
    fn active_secrets(&self) -> Option<&StoredProviderSecrets> {
        let choice = self.choice.as_ref()?;
        self.providers.get(&bucket_key(choice))
    }
    fn public(&self) -> LlmSettings {
        let provider_credentials: BTreeMap<String, ProviderCredentialStatus> = self
            .providers
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.clone(), v.status()))
            .collect();
        let active = self.active_secrets();
        let active_status = active.map(StoredProviderSecrets::status).unwrap_or_default();
        let has_legacy_secret = self.secret.is_some();
        let has_credential = match &self.choice {
            Some(c) if c.provider.is_official() => {
                active.is_some_and(StoredProviderSecrets::has_any_credential)
            }
            Some(_) => active_status.has_api_key || has_legacy_secret,
            None => has_legacy_secret,
        };
        LlmSettings {
            revision: self.revision,
            choice: self.choice.clone(),
            has_credential,
            has_api_key: active_status.has_api_key || (!self.choice.as_ref().is_some_and(|c| c.provider.is_official()) && has_legacy_secret),
            has_client_secret: active_status.has_client_secret,
            has_oauth_credentials: active_status.has_oauth_credentials,
            oauth_expires_at: active_status.oauth_expires_at,
            oauth_account_label: active_status.oauth_account_label,
            provider_credentials,
        }
    }
    fn validate(&self) -> Result<()> {
        if self.schema_version != 1 || self.revision == 0 || self.revision > MAX_WIRE_INTEGER {
            return Err(LlmSettingsError::Invalid);
        }
        if let Some(choice) = &self.choice {
            choice.validate()?;
        }
        if let Some(secret) = &self.secret {
            check_secret_len(secret, 8192)?;
        }
        for (key, entry) in &self.providers {
            if key.is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
                return Err(LlmSettingsError::Invalid);
            }
            entry.validate()?;
        }
        Ok(())
    }
}
fn apply_change(
    current: &Option<Zeroizing<String>>,
    change: Option<CredentialChange>,
    max_len: usize,
) -> Result<Option<Zeroizing<String>>> {
    match change.unwrap_or(CredentialChange::Keep) {
        CredentialChange::Keep => Ok(current.clone()),
        CredentialChange::Clear => Ok(None),
        CredentialChange::Replace { secret } => {
            let secret = Zeroizing::new(secret);
            check_secret_len(&secret, max_len)?;
            Ok(Some(secret))
        }
    }
}
fn insert_opt_str(map: &mut Map<String, Value>, key: &str, val: Option<&str>) {
    if let Some(s) = val.filter(|s| !s.is_empty()) {
        map.insert(key.into(), Value::String(s.into()));
    }
}
fn build_worker_config(
    map: &mut Map<String, Value>,
    choice: &LlmChoice,
    secrets: Option<&StoredProviderSecrets>,
    legacy_secret: Option<&str>,
    is_probe: bool,
) -> Result<()> {
    map.insert("provider".into(), json!(choice.provider));
    map.insert("route".into(), json!(choice.route));
    map.insert("model".into(), json!(choice.model));
    let api_key = secrets
        .and_then(|s| s.api_key.as_ref().map(|v| v.as_str()))
        .or(legacy_secret);
    if !choice.provider.is_official() {
        map.insert("endpoint".into(), json!(choice.endpoint));
        if is_probe {
            map.insert("api_key".into(), json!(api_key));
        } else if let Some(k) = api_key {
            map.insert("api_key".into(), Value::String(k.into()));
        }
        insert_opt_str(map, "proxyMode", choice.normalized_proxy_mode());
        insert_opt_str(map, "proxyUrl", choice.proxy_url.as_deref());
        if let Some(si) = choice.supports_image {
            map.insert("supportsImage".into(), Value::Bool(si));
        }
        return Ok(());
    }
    if let Some(ep) = choice.effective_endpoint() {
        map.insert("baseUrl".into(), Value::String(ep.into()));
    }
    if is_probe {
        map.insert("timeoutMs".into(), json!(25000));
    }
    insert_opt_str(map, "apiKey", api_key);
    insert_opt_str(map, "authMode", choice.normalized_auth_mode());
    insert_opt_str(map, "project", choice.project.as_deref());
    let location = choice.location.as_deref().filter(|s| !s.is_empty()).or_else(|| {
        (choice.provider.canonical_str() == "google-vertex").then_some("global")
    });
    insert_opt_str(map, "location", location);
    insert_opt_str(map, "serviceAccountPath", choice.service_account_path.as_deref());
    insert_opt_str(map, "region", choice.aws_region.as_deref());
    insert_opt_str(map, "awsProfile", choice.aws_profile.as_deref());
    insert_opt_str(map, "proxyMode", choice.normalized_proxy_mode());
    insert_opt_str(map, "proxyUrl", choice.proxy_url.as_deref());
    let client_id = choice
        .client_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| secrets.and_then(|s| s.client_id.as_deref()));
    insert_opt_str(map, "clientId", client_id);
    if let Some(s) = secrets {
        insert_opt_str(map, "clientSecret", s.client_secret.as_ref().map(|v| v.as_str()));
        insert_opt_str(map, "awsAccessKeyId", s.aws_access_key_id.as_ref().map(|v| v.as_str()));
        insert_opt_str(map, "awsSecretAccessKey", s.aws_secret_access_key.as_ref().map(|v| v.as_str()));
        insert_opt_str(map, "awsSessionToken", s.aws_session_token.as_ref().map(|v| v.as_str()));
        insert_opt_str(map, "awsBearerToken", s.aws_bearer_token.as_ref().map(|v| v.as_str()));
        if let Some(raw_oauth) = s.oauth.as_ref().map(|v| v.as_str()) {
            let val: Value =
                serde_json::from_str(raw_oauth).map_err(|_| LlmSettingsError::Unavailable)?;
            map.insert("oauth".into(), val);
        }
    }
    if let Some(si) = choice.supports_image {
        map.insert("supportsImage".into(), Value::Bool(si));
    }
    Ok(())
}
impl LlmSettingsStore {
    fn persist(&self, next: &Stored) -> Result<()> {
        let raw =
            Zeroizing::new(serde_json::to_vec(next).map_err(|_| LlmSettingsError::Unavailable)?);
        self.document
            .write(&raw)
            .map_err(|_| LlmSettingsError::Unavailable)
    }
    /// Native Pi initialization after an explicit conversation/probe action.
    pub fn with_pi_configuration<T>(
        &self,
        expected: u64,
        write: impl FnOnce(&LlmChoice, Option<&str>) -> T,
    ) -> Result<T> {
        let state = self
            .state
            .lock()
            .map_err(|_| LlmSettingsError::Unavailable)?;
        if state.revision != expected {
            return Err(LlmSettingsError::Changed);
        }
        let choice = state.choice.as_ref().ok_or(LlmSettingsError::Unavailable)?;
        choice.validate()?;
        let key = state
            .active_secrets()
            .and_then(|s| s.api_key.as_ref().map(|v| v.as_str()))
            .or_else(|| (!choice.provider.is_official()).then_some(state.secret.as_ref().map(|v| v.as_str())).flatten());
        if !choice.provider.is_official() && choice.route == LlmRoute::ExternalHttps && key.is_none()
        {
            return Err(LlmSettingsError::Unavailable);
        }
        Ok(write(choice, key))
    }
    /// Trusted native Agent initialization only. A saved external configuration
    /// cannot use this local transport or bypass the external data gateway.
    pub fn with_loopback_configuration<T>(
        &self,
        expected: u64,
        write: impl FnOnce(&LlmChoice, Option<&str>) -> T,
    ) -> Result<T> {
        let state = self
            .state
            .lock()
            .map_err(|_| LlmSettingsError::Unavailable)?;
        if state.revision != expected {
            return Err(LlmSettingsError::Changed);
        }
        let choice = state.choice.as_ref().ok_or(LlmSettingsError::Unavailable)?;
        if choice.route != LlmRoute::Loopback || choice.provider != LlmProvider::OpenaiCompatible {
            return Err(LlmSettingsError::Invalid);
        }
        choice.validate()?;
        let key = state
            .active_secrets()
            .and_then(|s| s.api_key.as_ref().map(|v| v.as_str()))
            .or_else(|| state.secret.as_ref().map(|v| v.as_str()));
        Ok(write(choice, key))
    }
    pub fn open(document: ProtectedDocument) -> Result<Self> {
        let raw = document
            .read()
            .map_err(|_| LlmSettingsError::Unavailable)?
            .map(Zeroizing::new);
        let state = if let Some(raw) = raw {
            if raw.len() > 1024 * 1024 {
                return Err(LlmSettingsError::Unavailable);
            }
            let disk = serde_json::from_slice::<StoredDisk>(&raw)
                .map_err(|_| LlmSettingsError::Unavailable)?;
            let is_legacy_oauth = disk
                .choice
                .as_ref()
                .and_then(|v| v.get("provider").and_then(|p| p.as_str()))
                == Some("openai_codex");
            if is_legacy_oauth || disk.follow_codex {
                Stored {
                    schema_version: disk.schema_version,
                    revision: disk.revision,
                    choice: None,
                    secret: None,
                    providers: disk.providers,
                }
            } else {
                let choice = match disk.choice {
                    Some(value) => Some(
                        serde_json::from_value::<LlmChoice>(value)
                            .map_err(|_| LlmSettingsError::Unavailable)?,
                    ),
                    None => None,
                };
                let mut providers = disk.providers;
                if let (Some(c), Some(sec)) = (&choice, &disk.secret) {
                    let bkey = bucket_key(c);
                    let entry = providers.entry(bkey).or_default();
                    if entry.api_key.is_none() {
                        entry.api_key = Some(sec.clone());
                        entry.api_key_origin = Some(
                            c.effective_endpoint().map(endpoint_origin).unwrap_or_default(),
                        );
                    }
                }
                Stored {
                    schema_version: disk.schema_version,
                    revision: disk.revision,
                    choice,
                    secret: disk.secret,
                    providers,
                }
            }
        } else {
            Stored {
                schema_version: 1,
                revision: 1,
                choice: None,
                secret: None,
                providers: BTreeMap::new(),
            }
        };
        state.validate()?;
        Ok(Self {
            document,
            state: Mutex::new(state),
        })
    }
    pub fn snapshot(&self) -> Result<LlmSettings> {
        Ok(self
            .state
            .lock()
            .map_err(|_| LlmSettingsError::Unavailable)?
            .public())
    }
    pub fn save(
        &self,
        expected: u64,
        choice: LlmChoice,
        credential: CredentialChange,
    ) -> Result<LlmSettings> {
        self.save_with_secrets(expected, choice, credential, None)
    }
    pub fn save_with_secrets(
        &self,
        expected: u64,
        choice: LlmChoice,
        credential: CredentialChange,
        secrets: Option<ProviderSecretChanges>,
    ) -> Result<LlmSettings> {
        choice.validate()?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| LlmSettingsError::Unavailable)?;
        if state.revision != expected || expected >= MAX_WIRE_INTEGER {
            return Err(LlmSettingsError::Changed);
        }
        let mut next = state.clone();
        let bkey = bucket_key(&choice);
        let origin = choice.effective_endpoint().map(endpoint_origin).unwrap_or_default();
        let mut entry = next.providers.get(&bkey).cloned().unwrap_or_default();
        let changes = secrets.unwrap_or_default();
        let api_change = changes.api_key.unwrap_or(credential);
        let api_max = if choice.provider.is_official() { 8192 } else { 4096 };
        let same_api_origin = if choice.provider.is_official() {
            entry.api_key_origin.as_deref().unwrap_or("") == origin.as_str()
        } else {
            state.choice.as_ref().is_some_and(|old| {
                old.provider == choice.provider && endpoint_origin(&old.endpoint) == origin
            })
        };
        let next_api = match api_change {
            CredentialChange::Keep => {
                if same_api_origin {
                    entry.api_key.clone()
                } else {
                    None
                }
            }
            CredentialChange::Clear => None,
            CredentialChange::Replace { secret } => {
                let secret = Zeroizing::new(secret);
                check_secret_len(&secret, api_max)?;
                Some(secret)
            }
        };
        entry.api_key_origin = next_api.as_ref().map(|_| origin);
        entry.api_key = next_api;
        entry.client_secret = apply_change(&entry.client_secret, changes.client_secret, 4096)?;
        entry.aws_access_key_id = apply_change(&entry.aws_access_key_id, changes.aws_access_key_id, 4096)?;
        entry.aws_secret_access_key = apply_change(&entry.aws_secret_access_key, changes.aws_secret_access_key, 4096)?;
        entry.aws_session_token = apply_change(&entry.aws_session_token, changes.aws_session_token, 4096)?;
        entry.aws_bearer_token = apply_change(&entry.aws_bearer_token, changes.aws_bearer_token, 4096)?;
        if let Some(cid) = choice.client_id.as_deref().map(str::trim) {
            entry.client_id = (!cid.is_empty()).then(|| cid.to_owned());
        }
        let legacy_secret = if choice.provider.is_official() {
            None
        } else {
            entry.api_key.clone()
        };
        if entry.is_empty() {
            next.providers.remove(&bkey);
        } else {
            next.providers.insert(bkey, entry);
        }
        next.schema_version = 1;
        next.revision = expected + 1;
        next.choice = Some(choice);
        next.secret = legacy_secret;
        self.persist(&next)?;
        *state = next;
        Ok(state.public())
    }
    pub fn set_oauth_client(
        &self,
        provider: &str,
        client_id: Option<&str>,
        client_secret: Option<&str>,
    ) -> Result<()> {
        let canonical = canonical_provider_id(provider);
        if !is_official_provider(canonical) {
            return Err(LlmSettingsError::Invalid);
        }
        let mut state = self.state.lock().map_err(|_| LlmSettingsError::Unavailable)?;
        let mut next = state.clone();
        let entry = next.providers.entry(canonical.to_owned()).or_default();
        if let Some(cid) = client_id.map(str::trim).filter(|s| !s.is_empty()) {
            check_opt_text(cid)?;
            entry.client_id = Some(cid.to_owned());
        }
        if let Some(cs) = client_secret.map(str::trim).filter(|s| !s.is_empty()) {
            check_secret_len(cs, 4096)?;
            entry.client_secret = Some(Zeroizing::new(cs.to_owned()));
        }
        if entry.is_empty() {
            next.providers.remove(canonical);
        }
        self.persist(&next)?;
        *state = next;
        Ok(())
    }
    pub fn set_oauth_credentials(
        &self,
        provider: &str,
        credentials_json: Zeroizing<String>,
    ) -> Result<()> {
        let canonical = canonical_provider_id(provider);
        if !is_official_provider(canonical) {
            return Err(LlmSettingsError::Invalid);
        }
        check_oauth_json(&credentials_json)?;
        let mut state = self.state.lock().map_err(|_| LlmSettingsError::Unavailable)?;
        let mut next = state.clone();
        let entry = next.providers.entry(canonical.to_owned()).or_default();
        entry.oauth = Some(credentials_json);
        self.persist(&next)?;
        *state = next;
        Ok(())
    }
    pub fn refresh_oauth_credentials(
        &self,
        provider: &str,
        credentials_json: Zeroizing<String>,
    ) -> Result<()> {
        self.set_oauth_credentials(provider, credentials_json)
    }
    pub fn set_provider_api_key(
        &self,
        provider: &str,
        api_key: Zeroizing<String>,
    ) -> Result<()> {
        let canonical = canonical_provider_id(provider);
        if !is_official_provider(canonical) {
            return Err(LlmSettingsError::Invalid);
        }
        check_secret_len(&api_key, 8192)?;
        let mut state = self.state.lock().map_err(|_| LlmSettingsError::Unavailable)?;
        let mut next = state.clone();
        let entry = next.providers.entry(canonical.to_owned()).or_default();
        entry.api_key = Some(api_key);
        entry.api_key_origin = Some(String::new());
        self.persist(&next)?;
        *state = next;
        Ok(())
    }
    pub fn logout_provider(&self, provider: &str) -> Result<LlmSettings> {
        let canonical = canonical_provider_id(provider);
        if !is_official_provider(canonical) {
            return Err(LlmSettingsError::Invalid);
        }
        let mut state = self.state.lock().map_err(|_| LlmSettingsError::Unavailable)?;
        let mut next = state.clone();
        let mut removed = false;
        if let Some(entry) = next.providers.get_mut(canonical) {
            if entry.oauth.take().is_some() {
                removed = true;
            }
            if entry.is_empty() {
                next.providers.remove(canonical);
            }
        }
        if removed
            && next.choice.as_ref().is_some_and(|c| c.provider.canonical_str() == canonical)
            && next.revision < MAX_WIRE_INTEGER
        {
            next.revision += 1;
        }
        if removed {
            self.persist(&next)?;
            *state = next;
        }
        Ok(state.public())
    }
    pub fn with_oauth_context<T>(
        &self,
        provider: &str,
        f: impl FnOnce(Option<&str>, Option<&str>, Option<&str>, Option<&str>) -> T,
    ) -> Result<T> {
        let canonical = canonical_provider_id(provider);
        if !is_official_provider(canonical) {
            return Err(LlmSettingsError::Invalid);
        }
        let state = self.state.lock().map_err(|_| LlmSettingsError::Unavailable)?;
        let entry = state.providers.get(canonical);
        let choice = state.choice.as_ref();
        let client_id = entry
            .and_then(|e| e.client_id.as_deref())
            .or_else(|| choice.filter(|c| c.provider.canonical_str() == canonical).and_then(|c| c.client_id.as_deref()));
        let client_secret = entry.and_then(|e| e.client_secret.as_ref().map(|v| v.as_str()));
        let proxy_mode = choice.and_then(LlmChoice::normalized_proxy_mode);
        let proxy_url = choice.and_then(|c| c.proxy_url.as_deref());
        Ok(f(client_id, client_secret, proxy_mode, proxy_url))
    }
    /// Sends only configuration to an owned anonymous pipe. The receiving probe
    /// has a fixed public ping; no caller-provided prompt, memory or tool exists.
    pub fn write_connection_probe(&self, expected: u64, mut writer: impl Write) -> Result<()> {
        let state = self.state.lock().map_err(|_| LlmSettingsError::Unavailable)?;
        if state.revision != expected {
            return Err(LlmSettingsError::Changed);
        }
        let choice = state.choice.as_ref().ok_or(LlmSettingsError::Unavailable)?;
        choice.validate()?;
        let active = state.active_secrets();
        let legacy_secret = (!choice.provider.is_official())
            .then_some(state.secret.as_ref().map(|v| v.as_str()))
            .flatten();
        if !choice.provider.is_official()
            && choice.route == LlmRoute::ExternalHttps
            && active.and_then(|s| s.api_key.as_ref()).is_none()
            && legacy_secret.is_none()
        {
            return Err(LlmSettingsError::Unavailable);
        }
        let mut map = Map::new();
        map.insert("schema_version".into(), json!(1));
        build_worker_config(&mut map, choice, active, legacy_secret, true)?;
        let mut raw = Zeroizing::new(
            serde_json::to_vec(&Value::Object(map)).map_err(|_| LlmSettingsError::Unavailable)?,
        );
        raw.push(b'\n');
        writer
            .write_all(&raw)
            .map_err(|_| LlmSettingsError::Unavailable)
    }
    /// Builds a closed `initialize` JSON frame (without trailing newline) inside a zeroizing buffer.
    pub fn write_pi_initialize_payload<T>(
        &self,
        expected: u64,
        request_id: &str,
        session: &str,
        tools: &Value,
        write: impl FnOnce(&LlmChoice, &[u8]) -> T,
    ) -> Result<T> {
        let state = self.state.lock().map_err(|_| LlmSettingsError::Unavailable)?;
        if state.revision != expected {
            return Err(LlmSettingsError::Changed);
        }
        let choice = state.choice.as_ref().ok_or(LlmSettingsError::Unavailable)?;
        choice.validate()?;
        let active = state.active_secrets();
        let legacy_secret = (!choice.provider.is_official())
            .then_some(state.secret.as_ref().map(|v| v.as_str()))
            .flatten();
        if !choice.provider.is_official()
            && choice.route == LlmRoute::ExternalHttps
            && active.and_then(|s| s.api_key.as_ref()).is_none()
            && legacy_secret.is_none()
        {
            return Err(LlmSettingsError::Unavailable);
        }
        let mut map = Map::new();
        map.insert("schema_version".into(), json!(1));
        map.insert("type".into(), json!("initialize"));
        map.insert("request_id".into(), json!(request_id));
        map.insert("session".into(), json!(session));
        map.insert("tools".into(), tools.clone());
        build_worker_config(&mut map, choice, active, legacy_secret, false)?;
        let raw = Zeroizing::new(
            serde_json::to_vec(&Value::Object(map)).map_err(|_| LlmSettingsError::Unavailable)?,
        );
        Ok(write(choice, &raw))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_storage::ProfileKey;
    #[test]
    fn custom_openai_compatible_paths_and_legacy_oauth_migration() {
        for endpoint in [
            "https://qianfan.baidubce.com/v2",
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "https://qianfan.baidubce.com/v2/tokenplan/personal",
        ] {
            let c = LlmChoice {
                provider: LlmProvider::OpenaiCompatible,
                endpoint: endpoint.into(),
                model: "qianfan-code-latest".into(),
                route: LlmRoute::ExternalHttps,
                ..Default::default()
            };
            assert!(c.validate().is_ok(), "{endpoint}");
        }
        for bad in [
            "https://qianfan.baidubce.com/",
            "https://qianfan.baidubce.com/v2/../v1",
            "https://qianfan.baidubce.com/v2?key=1",
        ] {
            let c = LlmChoice {
                provider: LlmProvider::OpenaiCompatible,
                endpoint: bad.into(),
                model: "m".into(),
                route: LlmRoute::ExternalHttps,
                ..Default::default()
            };
            assert!(c.validate().is_err(), "{bad}");
        }
        assert!(serde_json::from_str::<LlmChoice>(
            r#"{"provider":"openai_codex","endpoint":"https://chatgpt.com/backend-api","model":"gpt-6.1-sol","route":"external_https"}"#
        ).is_err());
        let hyphen: LlmChoice = serde_json::from_str(
            r#"{"provider":"openai-codex","model":"gpt-6.1-sol","route":"external_https"}"#,
        ).unwrap();
        assert_eq!(hyphen.provider, LlmProvider::Official("openai-codex".into()));
        assert!(hyphen.validate().is_ok());

        let dir = tempfile::tempdir().unwrap();
        let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [77; 32]);
        let doc = key.protected_document(dir.path().join("llm.aead"), "MDL-LLM-v1").unwrap();
        doc.write(br#"{"schema_version":1,"revision":5,"choice":{"provider":"openai_codex","endpoint":"https://chatgpt.com/backend-api","model":"gpt-6.1-sol","route":"external_https"},"secret":null,"follow_codex":true}"#).unwrap();
        let store = LlmSettingsStore::open(doc).unwrap();
        let snap = store.snapshot().unwrap();
        assert_eq!(snap.revision, 5);
        assert!(snap.choice.is_none());
        assert!(!snap.has_credential);
    }
    #[test]
    fn official_providers_keep_isolated_secrets_and_preserve_unknown_oauth_fields() {
        let dir = tempfile::tempdir().unwrap();
        let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [88; 32]);
        let doc = key.protected_document(dir.path().join("llm.aead"), "MDL-LLM-v1").unwrap();
        let store = LlmSettingsStore::open(doc).unwrap();
        let ultra = LlmChoice {
            provider: LlmProvider::Official("google-ai-ultra".into()),
            model: "gemini-4-neon".into(),
            route: LlmRoute::ExternalHttps,
            auth_mode: Some("oauth".into()),
            client_id: Some("cid-123".into()),
            proxy_mode: Some("custom".into()),
            proxy_url: Some("http://127.0.0.1:7890".into()),
            ..Default::default()
        };
        let s1 = store.save_with_secrets(1, ultra.clone(), CredentialChange::Keep, Some(ProviderSecretChanges {
            client_secret: Some(CredentialChange::Replace { secret: "cs-canary".into() }),
            ..Default::default()
        })).unwrap();
        assert!(s1.has_client_secret && !s1.has_oauth_credentials);
        assert!(!serde_json::to_string(&s1).unwrap().contains("cs-canary"));
        store.set_oauth_credentials("google-ai-ultra", Zeroizing::new(
            r#"{"type":"oauth","access":"acc-canary","refresh":"ref-canary","expires":1900000000000,"dpopKey":{"kty":"EC"},"dpopNonce":"n-1","email":"u@example.test"}"#.into()
        )).unwrap();
        let s2 = store.snapshot().unwrap();
        assert_eq!(s2.revision, 2);
        assert!(s2.has_oauth_credentials && s2.has_credential);
        assert_eq!(s2.oauth_expires_at, Some(1900000000000));
        assert_eq!(s2.oauth_account_label.as_deref(), Some("u@example.test"));
        let dumped = serde_json::to_string(&s2).unwrap();
        assert!(!dumped.contains("acc-canary") && !dumped.contains("ref-canary") && !dumped.contains("n-1"));
        let anthropic = LlmChoice {
            provider: LlmProvider::Official("anthropic".into()),
            model: "claude-sonnet-4-5".into(),
            route: LlmRoute::ExternalHttps,
            auth_mode: Some("api_key".into()),
            ..Default::default()
        };
        let s3 = store.save(2, anthropic, CredentialChange::Replace { secret: "sk-ant-canary".into() }).unwrap();
        assert!(s3.has_api_key && !s3.has_oauth_credentials);
        let s4 = store.save(3, ultra, CredentialChange::Keep).unwrap();
        assert!(s4.has_oauth_credentials && s4.has_client_secret);
        let mut probe = vec![];
        store.write_connection_probe(4, &mut probe).unwrap();
        let pv: Value = serde_json::from_slice(&probe).unwrap();
        assert_eq!(pv["proxyMode"], "explicit");
        assert_eq!(pv["clientId"], "cid-123");
        assert_eq!(pv["clientSecret"], "cs-canary");
        assert_eq!(pv["oauth"]["dpopNonce"], "n-1");
        assert_eq!(pv["oauth"]["dpopKey"]["kty"], "EC");
    }
}
