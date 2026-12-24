//! Independent device observations for one controller operation.
use memoweave_domain::{DeviceId, RunId};
use std::collections::BTreeMap;

struct Target {
    generation: u64,
    confirmation: Option<Option<u64>>,
}

pub(super) struct PhoneStopCohort {
    pub operation: RunId,
    targets: BTreeMap<String, Target>,
}

impl PhoneStopCohort {
    pub fn new(operation: RunId, devices: impl IntoIterator<Item = (DeviceId, u64)>) -> Self {
        let targets = devices
            .into_iter()
            .map(|(device, generation)| {
                (
                    device.to_string(),
                    Target {
                        generation,
                        confirmation: None,
                    },
                )
            })
            .collect();
        Self { operation, targets }
    }

    pub fn confirm(
        &mut self,
        operation: RunId,
        device: DeviceId,
        generation: u64,
        last_sequence: Option<u64>,
    ) {
        if self.operation == operation
            && let Some(target) = self.targets.get_mut(&device.to_string())
            && target.generation == generation
        {
            target.confirmation.get_or_insert(last_sequence);
        }
    }

    pub fn has_targets(&self) -> bool {
        !self.targets.is_empty()
    }

    pub fn confirmed_generation(&self, device: &str, generation: u64) -> bool {
        self.targets
            .get(device)
            .is_some_and(|target| target.generation == generation && target.confirmation.is_some())
    }

    /// The optional sequence is meaningful only for one device's source stream.
    pub fn observed(&self, operation: RunId) -> Option<Option<u64>> {
        if self.operation != operation
            || !self.has_targets()
            || self
                .targets
                .values()
                .any(|target| target.confirmation.is_none())
        {
            return None;
        }
        if self.targets.len() == 1 {
            return self.targets.values().next()?.confirmation;
        }
        Some(None)
    }
}
