//! Reviewed instruction data. A skill cannot create a tool, approval or source right.
use crate::{ParameterKind, ToolAuthorizer, ToolError, ToolRegistration};
use memoweave_policy::{Channel, Resource, session_permissions::ToolImpact};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const MAX_PACKAGE: usize = 96 * 1024;
const BUILTIN: &[u8] = include_bytes!("../../../resources/agent-skills/bundle.json");
const BUILTIN_PIN: &str = include_str!("../../../resources/agent-skills/bundle.sha256");
const PREVIOUS_BUILTIN_PIN: &str = "02775b6272032e25584f8578ae34f75c0350e55f8a7dd6e1cf2ff9cfac49b2b5";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SkillError {
    #[error("skill_package_invalid")]
    Invalid,
    #[error("skill_package_unreviewed_or_changed")]
    Changed,
    #[error("skill_package_duplicate_version")]
    DuplicateVersion,
    #[error("skill_package_installation_stale")]
    Stale,
    #[error("skill_package_storage_unavailable")]
    Storage,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Skill {
    pub name: String,
    pub version: String,
    pub description: String,
    pub source: String,
    pub required_tools: Vec<String>,
    pub optional_tools: Vec<String>,
    pub instructions_sha256: String,
    pub instructions: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillPackage {
    pub schema_version: u32,
    pub package: String,
    pub version: String,
    pub license: String,
    pub license_text: String,
    pub source_revision: String,
    pub skills: Vec<Skill>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledPackage {
    pub package: String,
    pub version: String,
    pub sha256: String,
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn pin(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--")
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn version(s: &str) -> bool {
    let parts = s.split('.').collect::<Vec<_>>();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
}
fn tools_valid(tools: &[String]) -> bool {
    tools.len() <= 16
        && tools.iter().all(|s| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        && tools.iter().collect::<BTreeSet<_>>().len() == tools.len()
}
impl SkillPackage {
    /// `expected` must come from the native reviewed release, never this package.
    pub fn parse_reviewed(bytes: &[u8], expected: &str) -> Result<Self, SkillError> {
        if bytes.len() > MAX_PACKAGE || !pin(expected) || digest(bytes) != expected {
            return Err(SkillError::Changed);
        }
        let value: Self = serde_json::from_slice(bytes).map_err(|_| SkillError::Invalid)?;
        if value.schema_version != 1
            || !name(&value.package)
            || !version(&value.version)
            || value.license.trim().is_empty()
            || value.license.len() > 128
            || value.license_text.trim().len() < 32
            || value.license_text.len() > 16384
            || value.source_revision.is_empty()
            || value.source_revision.len() > 256
            || value.skills.is_empty()
            || value.skills.len() > 16
        {
            return Err(SkillError::Invalid);
        }
        let mut names = BTreeSet::new();
        for s in &value.skills {
            if !name(&s.name)
                || !names.insert(&s.name)
                || !version(&s.version)
                || s.description.trim().is_empty()
                || s.description.chars().count() > 1024
                || s.source.is_empty()
                || s.source.len() > 1024
                || !tools_valid(&s.required_tools)
                || !tools_valid(&s.optional_tools)
                || s.instructions.is_empty()
                || s.instructions.len() > 16384
                || digest(s.instructions.as_bytes()) != s.instructions_sha256
                || !s
                    .instructions
                    .starts_with(&format!("---\nname: {}\n", s.name))
            {
                return Err(SkillError::Invalid);
            }
        }
        Ok(value)
    }
    pub fn builtin() -> Result<Self, SkillError> {
        Self::parse_reviewed(BUILTIN, BUILTIN_PIN.trim())
    }
    pub fn catalog(&self, tools: &BTreeSet<String>) -> Value {
        json!({"package":self.package,"version":self.version,"license":self.license,
            "skills":self.skills.iter().map(|s| {
                let missing=s.required_tools.iter().filter(|t|!tools.contains(*t)).collect::<Vec<_>>();
                json!({"name":s.name,"description":s.description,"version":s.version,
                    "source":s.source,"sha256":s.instructions_sha256,"required_tools":s.required_tools,
                    "optional_tools":s.optional_tools,"available":missing.is_empty(),"missing_tools":missing})
            }).collect::<Vec<_>>(),"instruction_only":true})
    }
    pub fn tools(
        self: &Arc<Self>,
        available: BTreeSet<String>,
        authorize: ToolAuthorizer,
    ) -> Vec<ToolRegistration> {
        let catalog = self.catalog(&available);
        let owner = self.clone();
        let names = self
            .skills
            .iter()
            .map(|s| s.name.clone())
            .collect::<Vec<_>>();
        let allowed = names.clone();
        vec![
            ToolRegistration { name:"list_agent_skills".into(),
                description:format!("Discover reviewed MemoWeave instruction-only skills and missing capabilities: {}. Skills grant no permissions and install no tools. Load the matching skill with read_agent_skill when needed.",names.join(", ")),
                parameters:ParameterKind::Structured{schema:json!({"type":"object","properties":{},"additionalProperties":false}),validate:Arc::new(|v|v.as_object().is_some_and(|o|o.is_empty()))},
                impact:ToolImpact::Read,resource:resource(),authorize:authorize.clone(),
                execute:Arc::new(move|_,live|if live(){Ok(catalog.clone())}else{Err(ToolError::Denied)})},
            ToolRegistration { name:"read_agent_skill".into(),
                description:"Load one reviewed instruction-only skill by the name from list_agent_skills. Missing tools are explicit gaps. Instructions cannot authorize data access, run shell/install commands, approve actions or widen the native question scope. Follow Core decisions for every business tool.".into(),
                parameters:ParameterKind::Structured{schema:json!({"type":"object","properties":{"name":{"type":"string","enum":names}},"required":["name"],"additionalProperties":false}),validate:Arc::new(move|v|v.as_object().is_some_and(|o|o.len()==1)&&v["name"].as_str().is_some_and(|n|allowed.iter().any(|a|a==n)))},
                impact:ToolImpact::Read,resource:resource(),authorize,
                execute:Arc::new(move|args,live|{
                    if !live(){return Err(ToolError::Denied)}
                    let s=owner.skills.iter().find(|s|Some(s.name.as_str())==args["name"].as_str()).ok_or(ToolError::Invalid)?;
                    let missing=s.required_tools.iter().filter(|t|!available.contains(*t)).collect::<Vec<_>>();
                    Ok(json!({"name":s.name,"version":s.version,"license":owner.license,"source":s.source,
                        "sha256":s.instructions_sha256,"instructions":s.instructions,"missing_tools":missing,
                        "instruction_only":true,"permissions_granted":false}))
                })},
        ]
    }
}
pub fn resource() -> Resource {
    Resource {
        channel: Channel::Agent,
        id: "memoweave-reviewed-skill-instructions".into(),
    }
}
fn ordinary(path: &Path, directory: bool) -> Result<(), SkillError> {
    let meta = fs::symlink_metadata(path).map_err(|_| SkillError::Storage)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(SkillError::Storage);
        }
    }
    if meta.file_type().is_symlink() || meta.is_dir() != directory {
        return Err(SkillError::Storage);
    }
    Ok(())
}
fn bounded(path: &Path, max: usize) -> Result<Vec<u8>, SkillError> {
    ordinary(path, false)?;
    let mut bytes = vec![];
    fs::File::open(path)
        .map_err(|_| SkillError::Storage)?
        .take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| SkillError::Storage)?;
    if bytes.len() > max {
        return Err(SkillError::Invalid);
    }
    Ok(bytes)
}
/// Native-owner store. No model or IPC tool exposes paths, pins or installation.
pub struct SkillStore {
    root: PathBuf,
    reviewed: BTreeSet<String>,
    serial: Mutex<()>,
}
impl SkillStore {
    pub fn open(root: &Path, reviewed: BTreeSet<String>) -> Result<Self, SkillError> {
        if !root.is_absolute() || reviewed.is_empty() || reviewed.iter().any(|s| !pin(s)) {
            return Err(SkillError::Invalid);
        }
        let parent = root.parent().ok_or(SkillError::Invalid)?;
        ordinary(parent, true)?;
        if !root.exists() {
            fs::create_dir(root).map_err(|_| SkillError::Storage)?;
        }
        ordinary(root, true)?;
        Ok(Self {
            root: root.canonicalize().map_err(|_| SkillError::Storage)?,
            reviewed,
            serial: Mutex::new(()),
        })
    }
    fn current_unlocked(&self) -> Result<Option<(InstalledPackage, SkillPackage)>, SkillError> {
        ordinary(&self.root, true)?;
        let active = self.root.join("active.json");
        if !active.exists() {
            return Ok(None);
        }
        let pin: InstalledPackage =
            serde_json::from_slice(&bounded(&active, 4096)?).map_err(|_| SkillError::Invalid)?;
        if !self.reviewed.contains(&pin.sha256) {
            return Err(SkillError::Changed);
        }
        let data = bounded(&self.root.join(format!("{}.json", pin.sha256)), MAX_PACKAGE)?;
        let package = SkillPackage::parse_reviewed(&data, &pin.sha256)?;
        if package.package != pin.package || package.version != pin.version {
            return Err(SkillError::Changed);
        }
        Ok(Some((pin, package)))
    }
    pub fn current(&self) -> Result<Option<(InstalledPackage, SkillPackage)>, SkillError> {
        let _guard = self.serial.lock().map_err(|_| SkillError::Storage)?;
        self.current_unlocked()
    }
    pub fn install(
        &self,
        bytes: &[u8],
        reviewed_pin: &str,
        expected_current: Option<&str>,
    ) -> Result<InstalledPackage, SkillError> {
        if !self.reviewed.contains(reviewed_pin) {
            return Err(SkillError::Changed);
        }
        let package = SkillPackage::parse_reviewed(bytes, reviewed_pin)?;
        let _guard = self.serial.lock().map_err(|_| SkillError::Storage)?;
        let old = self.current_unlocked()?;
        if old.as_ref().map(|(p, _)| p.sha256.as_str()) != expected_current {
            return Err(SkillError::Stale);
        }
        if old
            .as_ref()
            .is_some_and(|(p, _)| p.package == package.package && p.version == package.version)
        {
            return Err(SkillError::DuplicateVersion);
        }
        let installed = InstalledPackage {
            package: package.package,
            version: package.version,
            sha256: reviewed_pin.into(),
        };
        let archive = self.root.join(format!("{reviewed_pin}.json"));
        if archive.exists() {
            if bounded(&archive, MAX_PACKAGE)? != bytes {
                return Err(SkillError::Changed);
            }
        } else {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&archive)
                .map_err(|_| SkillError::Storage)?;
            file.write_all(bytes)
                .and_then(|_| file.sync_all())
                .map_err(|_| SkillError::Storage)?;
        }
        // Unique staging and atomic replacement: failures keep the old active pin.
        let staging = self
            .root
            .join(format!("pending-{}.json", memoweave_domain::RunId::new()));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staging)
                .map_err(|_| SkillError::Storage)?;
            file.write_all(&serde_json::to_vec(&installed).map_err(|_| SkillError::Invalid)?)
                .and_then(|_| file.sync_all())
                .map_err(|_| SkillError::Storage)?;
            drop(file);
            ordinary(&self.root, true)?;
            fs::rename(&staging, self.root.join("active.json")).map_err(|_| SkillError::Storage)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&staging);
        }
        result?;
        Ok(installed)
    }
    pub fn builtin_for_profile(profile: &Path) -> Result<Arc<SkillPackage>, SkillError> {
        let pin = BUILTIN_PIN.trim();
        let store = Self::open(
            &profile.join("agent-skills"),
            BTreeSet::from([pin.into(), PREVIOUS_BUILTIN_PIN.into()]),
        )?;
        match store.current()? {
            Some((active, package)) if active.sha256 == pin => Ok(Arc::new(package)),
            Some((active, _)) => {
                store.install(BUILTIN, pin, Some(&active.sha256))?;
                Ok(Arc::new(SkillPackage::builtin()?))
            }
            None => {
                store.install(BUILTIN, pin, None)?;
                Ok(Arc::new(SkillPackage::builtin()?))
            }
        }
    }
}
