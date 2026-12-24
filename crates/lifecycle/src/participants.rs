//! OPS owns adapter construction; LIF only consumes public FND ports.
use crate::*;
use memoweave_domain::ports::*;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Debug, Clone)]
pub struct DerivedType {
    pub name: String,
    pub owner: &'static str,
    pub includes_original_binary: bool,
}
#[derive(Default)]
pub struct ParticipantRegistry {
    participants: BTreeMap<&'static str, Arc<dyn LifecycleParticipant>>,
    types: BTreeMap<String, DerivedType>,
}
impl ParticipantRegistry {
    pub fn register(&mut self, port: Arc<dyn LifecycleParticipant>) -> Result<(), LifecycleError> {
        let id = port.module_id();
        if id.len() != 3
            || !id.bytes().all(|b| b.is_ascii_uppercase())
            || self.participants.contains_key(id)
        {
            return Err(LifecycleError::Invalid);
        }
        self.participants.insert(id, port);
        Ok(())
    }
    pub fn enable_persistent_type(&mut self, kind: DerivedType) -> Result<(), LifecycleError> {
        if kind.name.is_empty()
            || kind.name.len() > 128
            || !kind
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            || self.types.contains_key(&kind.name)
        {
            return Err(LifecycleError::Invalid);
        }
        let caps = self
            .participants
            .get(kind.owner)
            .ok_or(LifecycleError::Unsupported)?
            .capabilities();
        if caps.contract_version != 2
            || !caps.dependencies
            || !caps.invalidate
            || !caps.cleanup
            || !caps.export
            || !caps.reassess
            || (kind.includes_original_binary && !caps.binary_only)
        {
            return Err(LifecycleError::Unsupported);
        }
        self.types.insert(kind.name.clone(), kind);
        Ok(())
    }
    pub fn require_persistent(&self, name: &str) -> Result<(), LifecycleError> {
        let kind = self.types.get(name).ok_or(LifecycleError::Unsupported)?;
        let caps = self
            .participants
            .get(kind.owner)
            .ok_or(LifecycleError::Unsupported)?
            .capabilities();
        if caps.contract_version != 2
            || !caps.dependencies
            || !caps.invalidate
            || !caps.cleanup
            || !caps.export
            || !caps.reassess
            || (kind.includes_original_binary && !caps.binary_only)
        {
            return Err(LifecycleError::Unsupported);
        }
        Ok(())
    }
    pub fn participants(&self) -> impl Iterator<Item = &Arc<dyn LifecycleParticipant>> {
        self.participants.values()
    }
}
