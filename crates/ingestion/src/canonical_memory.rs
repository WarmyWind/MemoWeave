//! No SQL, outbox, or filesystem writes for run-scoped canonical links.
use super::*;
#[derive(Default, Clone)]
pub(super) struct TemporaryState {
    nodes: BTreeMap<String, SourceRef>,
    groups: BTreeMap<String, String>,
    edges: BTreeSet<(String, String)>,
    receipts: BTreeMap<RunId, (String, CanonicalReceipt)>,
    generation: u64,
    proofs: BTreeMap<String, DuplicateProbe>,
}
impl CanonicalLinks {
    pub(super) fn apply_temporary(
        &self,
        op: CanonicalOperation,
        run: RunId,
    ) -> Result<CanonicalReceipt, IngestionError> {
        let hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&op).map_err(persistence)?)
        );
        let mut states = self.temporary.lock().map_err(persistence)?;
        if let Some((old, receipt)) = states.get(&run).and_then(|s| s.receipts.get(&op.operation)) {
            if *old != hash {
                return Err(IngestionError::Conflict);
            }
            return Ok(receipt.clone());
        }
        if states.get(&run).is_some_and(|s| s.receipts.len() >= 8192) {
            return Err(IngestionError::Invalid);
        }
        // Historical receipts are neither copied for every observation nor for
        // an idempotent retry. Only prepare the graph before its atomic update.
        let mut state = states
            .get(&run)
            .map(|s| TemporaryState {
                nodes: s.nodes.clone(),
                groups: s.groups.clone(),
                edges: s.edges.clone(),
                proofs: s.proofs.clone(),
                generation: s.generation,
                receipts: BTreeMap::new(),
            })
            .unwrap_or_default();
        let (anchors, add, detach) = match &op.action {
            CanonicalAction::AutoLink { probe } => {
                if self.detector.assess(probe)?.decision != DuplicateDecision::SameEvent {
                    return Err(IngestionError::Invalid);
                }
                (
                    vec![probe.left.source.clone(), probe.right.source.clone()],
                    Some((
                        probe.left.source.idempotency_key(),
                        probe.right.source.idempotency_key(),
                    )),
                    BTreeSet::new(),
                )
            }
            CanonicalAction::Detach {
                anchor,
                members,
                confirmation,
            } => {
                if members.is_empty()
                    || members.len() > 256
                    || self
                        .sources
                        .current(&confirmation.source, &op.use_scope)?
                        .kind
                        != SourceKind::UserCorrection
                    || self
                        .sources
                        .resolve(confirmation, &op.use_scope)?
                        .exact_text
                        .as_deref()
                        != Some(canonical_detach_confirmation(&anchor.source, members).as_str())
                {
                    return Err(IngestionError::Invalid);
                }
                (
                    vec![anchor.source.clone()],
                    None,
                    members.iter().map(SourceRef::idempotency_key).collect(),
                )
            }
        };
        let mut affected_groups = BTreeSet::new();
        for source in &anchors {
            let key = source.idempotency_key();
            let group = self.sources.ephemeral_group(source, &op.use_scope)?;
            state.nodes.insert(key.clone(), source.clone());
            state.groups.insert(key, group.clone());
            affected_groups.insert(group);
        }
        if state.nodes.len() > 4096 {
            return Err(IngestionError::Invalid);
        }
        let records = state
            .nodes
            .iter()
            .filter(|(key, _)| affected_groups.contains(&state.groups[*key]))
            .map(|(key, source)| Ok((key.clone(), self.sources.current(source, &op.use_scope)?)))
            .collect::<Result<BTreeMap<_, _>, IngestionError>>()?;
        if records.len() > 256 || detach.iter().any(|key| !records.contains_key(key)) {
            return Err(IngestionError::Invalid);
        }
        if let Some((a, b)) = add {
            if let CanonicalAction::AutoLink { probe } = &op.action {
                state.proofs.insert(pair_key(&a, &b), probe.clone());
            }
            state.edges.insert(if a < b { (a, b) } else { (b, a) });
        }
        state
            .edges
            .retain(|(a, b)| detach.contains(a) == detach.contains(b));
        let active = state
            .edges
            .iter()
            .map(|(a, b)| pair_key(a, b))
            .collect::<BTreeSet<_>>();
        state.proofs.retain(|key, _| active.contains(key));
        if state
            .edges
            .iter()
            .filter(|(a, _)| records.contains_key(a))
            .count()
            > 1024
        {
            return Err(IngestionError::Invalid);
        }
        let mut unseen = records.keys().cloned().collect::<BTreeSet<_>>();
        let mut assignments = BTreeMap::new();
        while let Some(seed) = unseen.pop_first() {
            let group = format!("source:{seed}");
            let mut pending = vec![seed];
            while let Some(key) = pending.pop() {
                assignments.insert(key.clone(), group.clone());
                for (a, b) in &state.edges {
                    let neighbor = if *a == key {
                        Some(b)
                    } else if *b == key {
                        Some(a)
                    } else {
                        None
                    };
                    if let Some(next) = neighbor
                        && unseen.remove(next)
                    {
                        pending.push(next.clone());
                    }
                }
            }
        }
        state.generation = state
            .generation
            .checked_add(1)
            .filter(|v| *v <= MAX_WIRE_INTEGER)
            .ok_or(IngestionError::Invalid)?;
        let receipt = CanonicalReceipt {
            operation: op.operation,
            generation: state.generation,
            members: records
                .iter()
                .map(|(key, r)| CanonicalMember {
                    source: r.source.clone(),
                    previous_group: state.groups[key].clone(),
                    current_group: assignments[key].clone(),
                })
                .collect(),
            creates_business_event: false,
        };
        let witnesses = records
            .values()
            .map(|r| (r.source.clone(), r.revision.clone()))
            .collect::<Vec<_>>();
        self.sources
            .set_ephemeral_groups(&op.use_scope, &witnesses, &assignments, || {
                self.live_refs(&op)
            })?;
        state.groups.extend(assignments);
        state.receipts = std::mem::take(&mut states.entry(run).or_default().receipts);
        state.receipts.insert(op.operation, (hash, receipt.clone()));
        states.insert(run, state);
        Ok(receipt)
    }
    pub(super) fn temporary_probes(
        &self,
        source: &SourceRef,
        run: RunId,
        scope: &UseScope,
    ) -> Result<(String, u64, Vec<DuplicateProbe>), IngestionError> {
        let group = self.sources.ephemeral_group(source, scope)?;
        let states = self.temporary.lock().map_err(persistence)?;
        let Some(state) = states.get(&run) else {
            return Ok((group, 0, vec![]));
        };
        let probes = state
            .proofs
            .values()
            .filter(|p| state.groups.get(&p.left.source.idempotency_key()) == Some(&group))
            .cloned()
            .collect();
        Ok((group, state.generation, probes))
    }
    pub(super) fn temporary_generation(&self, run: RunId) -> Result<u64, IngestionError> {
        Ok(self
            .temporary
            .lock()
            .map_err(persistence)?
            .get(&run)
            .map_or(0, |s| s.generation))
    }
    pub(super) fn temporary_member_sources(
        &self,
        run: RunId,
        group: &str,
    ) -> Result<Vec<SourceRef>, IngestionError> {
        let states = self.temporary.lock().map_err(persistence)?;
        let Some(state) = states.get(&run) else {
            return Ok(vec![]);
        };
        Ok(state
            .nodes
            .iter()
            .filter(|(key, _)| state.groups.get(*key).is_some_and(|g| g == group))
            .map(|(_, source)| source.clone())
            .collect())
    }
    pub(super) fn temporary_history(
        &self,
        source: &SourceRef,
        run: RunId,
        scope: &UseScope,
    ) -> Result<Vec<CanonicalReceipt>, IngestionError> {
        let states = self.temporary.lock().map_err(persistence)?;
        let Some(state) = states.get(&run) else {
            return Ok(vec![]);
        };
        let mut receipts = state
            .receipts
            .values()
            .filter(|(_, r)| r.members.iter().any(|m| m.source == *source))
            .map(|(_, r)| r.clone())
            .collect::<Vec<_>>();
        receipts.sort_by_key(|r| r.generation);
        for r in &mut receipts {
            r.members
                .retain(|m| self.sources.current(&m.source, scope).is_ok());
        }
        Ok(receipts)
    }
    /// OPS calls this with SourceStore::end_run at cancellation/session end.
    pub fn end_run(&self, run: RunId) -> Result<(), IngestionError> {
        let _edit = self.edits.lock().map_err(persistence)?;
        self.sources.reset_ephemeral_groups(run)?;
        self.temporary.lock().map_err(persistence)?.remove(&run);
        Ok(())
    }
}
