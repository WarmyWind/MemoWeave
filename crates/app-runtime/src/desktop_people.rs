//! Source-bound people projections for the native graph and person directory.
use super::*;
use crate::{
    desktop_root::kb_curation::parse_person_tokens,
    event_details::stable_id,
    kb_store::KbStore,
};
use memoweave_identity::person_mentions::{PersonMention, extract_mentions};
use memoweave_memory::EntityKind;
use memoweave_memory_graph::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn parse_entity_node_id(node_id: &str) -> Option<EntityId> {
    let raw = node_id.strip_prefix("entity:")?;
    let uuid = uuid::Uuid::parse_str(raw).ok()?;
    EntityId::try_from(uuid).ok()
}

pub(crate) fn canonical_person_core_lower(raw: &str) -> String {
    let (core, _) = parse_person_tokens(raw);
    let clean = core.trim();
    if clean.is_empty() {
        raw.trim().to_lowercase()
    } else {
        clean.to_lowercase()
    }
}

pub(crate) fn stable_unconfirmed_person_id(
    name: &str,
    variant: Option<(&str, &str)>,
) -> String {
    let core = canonical_person_core_lower(name);
    match variant {
        None => format!("person-mention:{}", stable_id(&("person-core-v1", core))),
        Some((identity, role)) => format!(
            "person-mention:{}",
            stable_id(&(
                "person-core-variant-v1",
                core,
                identity.trim().to_lowercase(),
                role.trim().to_lowercase(),
            ))
        ),
    }
}

fn push_alias_unique(dst: &mut Vec<String>, canonical_name: &str, extra: impl IntoIterator<Item = String>) {
    let canon_lower = canonical_name.trim().to_lowercase();
    for raw in extra {
        let clean = raw.trim().to_owned();
        let lower = clean.to_lowercase();
        if !clean.is_empty()
            && lower != canon_lower
            && !dst.iter().any(|x| x.trim().to_lowercase() == lower)
        {
            dst.push(clean);
        }
    }
}

#[derive(Clone)]
struct Candidate {
    /// Revision-independent deterministic ID derived strictly from normalized canonical core name.
    node_key: String,
    /// Revision-independent deterministic variant ID for incompatible same-name homonyms.
    variant_key: String,
    /// Occurrence-specific proof key for exact quote-span lookup in `ReadGraphEdge`.
    proof_key: String,
    mention: PersonMention,
    excerpt: String,
    reference: EvidenceRef,
}

impl DesktopRoot {
    fn source_people(&self, node: &GraphNode) -> Vec<Candidate> {
        let Some(source) = &node.source else {
            return vec![];
        };
        let Ok(view) = self.modules.sources.view(source, &UseScope::LongTerm) else {
            return vec![];
        };
        if node.revision.as_ref() != Some(&view.revision) {
            return vec![];
        }
        view.units
            .iter()
            .take(64)
            .flat_map(|unit| {
                extract_mentions(&unit.text).into_iter().map(|mention| {
                    let node_key = stable_unconfirmed_person_id(&mention.name, None);
                    let variant_key = stable_unconfirmed_person_id(
                        &mention.name,
                        Some((
                            mention.identity.as_deref().unwrap_or(""),
                            mention.project_role.as_deref().unwrap_or(""),
                        )),
                    );
                    let proof_key = format!(
                        "person-mention:{}",
                        stable_id(&(&view.revision, &unit.unit, mention.start, &mention.name))
                    );
                    let excerpt = unit
                        .text
                        .chars()
                        .skip(mention.start)
                        .take(mention.end - mention.start)
                        .collect();
                    Candidate {
                        node_key,
                        variant_key,
                        proof_key,
                        reference: EvidenceRef {
                            source: source.clone(),
                            source_revision: view.revision.clone(),
                            locator: EvidenceLocator::Text {
                                unit: unit.unit.clone(),
                                start_char: mention.start as u32,
                                end_char: mention.end as u32,
                            },
                        },
                        mention,
                        excerpt,
                    }
                })
            })
            .take(24)
            .collect()
    }

    pub(super) fn graph_mention_evidence(&self, node: &GraphNode) -> Option<EvidenceRef> {
        let candidates = self.source_people(node);
        candidates
            .iter()
            .find(|candidate| candidate.variant_key == node.id || candidate.proof_key == node.id)
            .or_else(|| candidates.iter().find(|candidate| candidate.node_key == node.id))
            .map(|candidate| candidate.reference.clone())
    }

    pub(super) fn unconfirmed_person_meta(
        &self,
        node: &GraphNode,
    ) -> (Option<String>, Option<String>) {
        let candidates = self.source_people(node);
        candidates
            .iter()
            .find(|candidate| candidate.variant_key == node.id || candidate.proof_key == node.id)
            .or_else(|| candidates.iter().find(|candidate| candidate.node_key == node.id))
            .map(|candidate| {
                (
                    candidate.mention.identity.clone(),
                    candidate.mention.project_role.clone(),
                )
            })
            .unwrap_or((None, None))
    }

    /// Resolve genuine source mention evidence for ANY MentionedIn / AssignedBy / AssignedTo edge,
    /// supporting confirmed `entity:<uuid>` people, merged aliases, and deduplicated batch edges.
    pub(super) fn graph_mention_evidence_for_edge(
        &self,
        edge: &EvidenceEdge,
        from: &GraphNode,
        to: &GraphNode,
        epochs: &Epochs,
    ) -> Vec<EvidenceRef> {
        let mut search_nodes: Vec<GraphNode> = Vec::new();
        if to.source.is_some() {
            search_nodes.push(to.clone());
        } else if to.kind == NodeKind::Event
            && let Some(event_id) = to.entity
        {
            if let Ok(Some(batch_graph)) = self.import_activities.graph(event_id) {
                for n in batch_graph.nodes {
                    if n.source.is_some() {
                        search_nodes.push(n);
                    }
                }
            } else if let Ok(record) = self
                .modules
                .outcomes
                .event(event_id, &UseScope::LongTerm, epochs)
            {
                let mut seen = BTreeSet::new();
                for ev in record.supporting_evidence() {
                    if seen.insert(ev.source.idempotency_key())
                        && let Ok(src) = self.modules.sources.current(&ev.source, &UseScope::LongTerm)
                    {
                        search_nodes.push(GraphNode {
                            id: format!("source:{}", src.source.idempotency_key()),
                            kind: NodeKind::Document,
                            label: src.display_name,
                            entity: Some(src.revision.entity_id),
                            source: Some(src.source),
                            revision: Some(src.revision),
                            time_label: None,
                            availability: "available".into(),
                        });
                    }
                }
            }
        }
        if from.source.is_some() {
            search_nodes.push(from.clone());
        }

        let mut names = BTreeSet::new();
        names.insert(from.label.trim().to_lowercase());
        if let Some(eid) = from.entity
            && let Ok(entry) = self.modules.memory.resolve_entity(eid)
        {
            names.insert(entry.entity.name.trim().to_lowercase());
            for alias in entry.entity.aliases {
                names.insert(alias.trim().to_lowercase());
            }
        }

        let mut exact = Vec::new();
        let mut by_name = Vec::new();
        for node in &search_nodes {
            for cand in self.source_people(node) {
                if cand.proof_key == edge.evidence_key {
                    exact.push(cand.reference);
                } else if names.contains(&cand.mention.name.trim().to_lowercase()) {
                    by_name.push(cand.reference);
                }
            }
        }
        if !exact.is_empty() {
            exact
        } else {
            by_name
        }
    }

    pub(super) fn add_people_relations(
        &self,
        nodes: &mut BTreeMap<String, GraphNode>,
        edges: &mut Vec<EvidenceEdge>,
        epochs: &Epochs,
    ) -> bool {
        let observations: Vec<_> = nodes
            .values()
            .filter(|node| node.kind == NodeKind::Observation)
            .filter_map(|node| node.entity.map(|id| (node.id.clone(), id)))
            .collect();
        let mut truncated = observations.len() > 12;
        for (key, id) in observations.into_iter().take(12) {
            let Ok(detail) = self
                .event_details
                .context_detail(DetailContext::Observation, id)
            else {
                continue;
            };
            let mut participants = BTreeSet::new();
            for unit in detail.sources.iter().flat_map(|source| &source.units) {
                let Some(speaker) = unit
                    .speaker
                    .as_ref()
                    .filter(|person| person.status == "user_confirmed")
                else {
                    continue;
                };
                let Some(segment) = &unit.speaker_review_key else {
                    continue;
                };
                let Ok(entry) = self.modules.memory.resolve_entity(speaker.id) else {
                    continue;
                };
                if entry.entity.kind != EntityKind::Person {
                    continue;
                }
                let person = format!("entity:{}", entry.entity.id);
                if nodes.len() >= MAX_NODES && !nodes.contains_key(&person) {
                    truncated = true;
                    continue;
                }
                nodes.entry(person.clone()).or_insert_with(|| GraphNode {
                    id: person.clone(),
                    kind: NodeKind::Person,
                    label: entry.entity.name.chars().take(256).collect(),
                    entity: Some(entry.entity.id),
                    source: None,
                    revision: Some(entry.revision),
                    time_label: None,
                    availability: "user_confirmed".into(),
                });
                participants.insert(person.clone());
                edges.push(EvidenceEdge {
                    from: person,
                    to: key.clone(),
                    relation: Relation::Speaker,
                    evidence_key: segment.clone(),
                    status: "user_confirmed".into(),
                });
            }
            truncated |= participants.len() > 8;
            let people: Vec<_> = participants.into_iter().take(8).collect();
            for (index, from) in people.iter().enumerate() {
                for to in &people[index + 1..] {
                    edges.push(EvidenceEdge {
                        from: from.clone(),
                        to: to.clone(),
                        relation: Relation::CoParticipant,
                        evidence_key: key.clone(),
                        status: "source_supported".into(),
                    });
                }
            }
        }
        let sources: Vec<_> = nodes
            .values()
            .filter(|node| node.source.is_some())
            .cloned()
            .collect();
        let kb_merges = self.kb.list_merges().unwrap_or_default();
        let kb_merges_with_labels = self.kb.list_merges_with_labels().unwrap_or_default();
        let kb_overrides = self.kb.list_overrides().unwrap_or_default();
        let mut merged_name_to_entity: BTreeMap<String, EntityId> = BTreeMap::new();
        for (_, target_id, merged_label) in &kb_merges_with_labels {
            let canon = KbStore::resolve_merge_target(&kb_merges, target_id);
            if let Some(eid) = parse_entity_node_id(&canon) {
                let full_lower = merged_label.trim().to_lowercase();
                if !full_lower.is_empty() {
                    merged_name_to_entity.insert(full_lower, eid);
                }
                let (core, _) = parse_person_tokens(merged_label);
                let core_lower = core.trim().to_lowercase();
                if core_lower.chars().count() >= 2 {
                    merged_name_to_entity.insert(core_lower, eid);
                }
            }
        }
        for (node_id, ov) in &kb_overrides {
            if ov.deleted {
                continue;
            }
            let canon = KbStore::resolve_merge_target(&kb_merges, node_id);
            if let Some(eid) = parse_entity_node_id(&canon)
                && let Some(aliases) = &ov.aliases
            {
                for alias in aliases {
                    let a_lower = alias.trim().to_lowercase();
                    if !a_lower.is_empty() {
                        merged_name_to_entity.entry(a_lower).or_insert(eid);
                    }
                    let (core, _) = parse_person_tokens(alias);
                    let core_lower = core.trim().to_lowercase();
                    if core_lower.chars().count() >= 2 {
                        merged_name_to_entity.entry(core_lower).or_insert(eid);
                    }
                }
            }
        }
        let mut seen_sources = BTreeSet::new();
        let mut unconfirmed_by_name: BTreeMap<
            String,
            Vec<(String, Option<String>, Option<String>)>,
        > = BTreeMap::new();
        let compatible = |a: Option<&str>, b: Option<&str>| a.is_none() || b.is_none() || a == b;
        for source in sources {
            let Some(reference) = &source.source else {
                continue;
            };
            if !seen_sources.insert(reference.idempotency_key()) {
                continue;
            }
            let parents: Vec<_> = edges
                .iter()
                .filter(|edge| edge.to == source.id)
                .filter_map(|edge| {
                    let node = nodes
                        .get(&edge.from)
                        .filter(|node| node.kind == NodeKind::Event)?;
                    let assignment = node.entity.is_some_and(|id| {
                        self.modules
                            .outcomes
                            .event(id, &UseScope::LongTerm, epochs)
                            .is_ok_and(|event| {
                                event.event.stage == memoweave_understanding::WorkStage::Assigned
                            })
                    });
                    Some((edge.from.clone(), assignment))
                })
                .collect();
            for candidate in self.source_people(&source) {
                let owner_id = self.profile.identity().owner;
                let confirmed = self
                    .modules
                    .memory
                    .find_entities(&candidate.mention.name, None)
                    .ok()
                    .and_then(|found| {
                        let matching: Vec<_> = found
                            .into_iter()
                            .filter(|entry| {
                                entry.entity.kind == EntityKind::Person
                                    && entry.entity.redirected_to.is_none()
                                    && (entry.entity.name.eq_ignore_ascii_case(&candidate.mention.name)
                                        || entry
                                            .entity
                                            .aliases
                                            .iter()
                                            .any(|a| a.eq_ignore_ascii_case(&candidate.mention.name)))
                            })
                            .collect();
                        matching
                            .iter()
                            .find(|e| e.entity.id == owner_id)
                            .cloned()
                            .or_else(|| matching.into_iter().next())
                    })
                    .and_then(|entry| {
                        let nid = format!("entity:{}", entry.entity.id);
                        let canon = KbStore::resolve_merge_target(&kb_merges, &nid);
                        if canon != nid {
                            parse_entity_node_id(&canon)
                                .and_then(|eid| self.modules.memory.resolve_entity(eid).ok())
                        } else {
                            Some(entry)
                        }
                    })
                    .or_else(|| {
                        // Also resolve mentions whose exact key OR normalized name was merged into a confirmed entity!
                        let key_target = kb_merges
                            .get(&candidate.node_key)
                            .or_else(|| kb_merges.get(&candidate.variant_key))
                            .or_else(|| kb_merges.get(&candidate.proof_key))
                            .map(|t| KbStore::resolve_merge_target(&kb_merges, t))
                            .and_then(|canon| parse_entity_node_id(&canon));
                        let name_lower = candidate.mention.name.trim().to_lowercase();
                        let (core, _) = parse_person_tokens(&candidate.mention.name);
                        let core_lower = core.trim().to_lowercase();
                        let target_eid = key_target
                            .or_else(|| merged_name_to_entity.get(&name_lower).copied())
                            .or_else(|| merged_name_to_entity.get(&core_lower).copied())?;
                        let resolved = self.modules.memory.resolve_entity(target_eid).ok()?;
                        (resolved.entity.kind == EntityKind::Person).then_some(resolved)
                    });
                let (key, edge_status, node_entity, node_revision, node_availability) =
                    if let Some(entry) = confirmed {
                        (
                            format!("entity:{}", entry.entity.id),
                            "user_confirmed",
                            Some(entry.entity.id),
                            Some(entry.revision),
                            "user_confirmed",
                        )
                    } else {
                        let core_key = canonical_person_core_lower(&candidate.mention.name);
                        let slots = unconfirmed_by_name.entry(core_key).or_default();
                        let key = if let Some(slot) = slots.iter_mut().find(|(_, id, role)| {
                            compatible(id.as_deref(), candidate.mention.identity.as_deref())
                                && compatible(
                                    role.as_deref(),
                                    candidate.mention.project_role.as_deref(),
                                )
                        }) {
                            if slot.1.is_none() && candidate.mention.identity.is_some() {
                                slot.1 = candidate.mention.identity.clone();
                            }
                            if slot.2.is_none() && candidate.mention.project_role.is_some() {
                                slot.2 = candidate.mention.project_role.clone();
                            }
                            slot.0.clone()
                        } else {
                            let assigned_key = if slots.is_empty() {
                                candidate.node_key.clone()
                            } else {
                                candidate.variant_key.clone()
                            };
                            slots.push((
                                assigned_key.clone(),
                                candidate.mention.identity.clone(),
                                candidate.mention.project_role.clone(),
                            ));
                            assigned_key
                        };
                        (
                            key,
                            "candidate_scope",
                            None,
                            source.revision.clone(),
                            "unconfirmed",
                        )
                    };
                if !nodes.contains_key(&key) && nodes.len() >= MAX_NODES {
                    return true;
                }
                let proof = candidate.proof_key;
                let role = candidate.mention.project_role.as_deref();
                for (parent, assignment) in &parents {
                    let relation = match (assignment, role) {
                        (true, Some("交办人")) => Relation::AssignedBy,
                        (true, Some("承接人" | "执行人")) => Relation::AssignedTo,
                        _ => Relation::MentionedIn,
                    };
                    edges.push(EvidenceEdge {
                        from: key.clone(),
                        to: parent.clone(),
                        relation,
                        evidence_key: proof.clone(),
                        status: edge_status.into(),
                    });
                }
                edges.push(EvidenceEdge {
                    from: key.clone(),
                    to: source.id.clone(),
                    relation: Relation::MentionedIn,
                    evidence_key: proof,
                    status: edge_status.into(),
                });
                nodes.entry(key.clone()).or_insert_with(|| GraphNode {
                    id: key,
                    kind: NodeKind::Person,
                    label: candidate.mention.name,
                    entity: node_entity,
                    source: if node_entity.is_some() { None } else { source.source.clone() },
                    revision: node_revision,
                    time_label: source.time_label.clone(),
                    availability: node_availability.into(),
                });
            }
        }
        truncated
    }

    pub(super) fn collect_unconfirmed_person_ids(&self, clean_name: &str) -> Vec<String> {
        let core = canonical_person_core_lower(clean_name);
        if core.is_empty() {
            return vec![];
        }
        let kb_merges = self.kb.list_merges().unwrap_or_default();
        let kb_overrides = self.kb.list_overrides().unwrap_or_default();
        let mut ids: BTreeSet<String> = BTreeSet::new();
        ids.insert(stable_unconfirmed_person_id(clean_name, None));
        for (nid, ov) in &kb_overrides {
            if !ov.deleted
                && nid.starts_with("person-mention:")
                && ov
                    .title
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty() && canonical_person_core_lower(t) == core)
            {
                ids.insert(nid.clone());
            }
        }
        if let Ok(DesktopView::MemoryGraph { graph }) = self.memory_graph(None, None) {
            for node in graph.nodes {
                if node.kind == NodeKind::Person
                    && node.id.starts_with("person-mention:")
                    && canonical_person_core_lower(&node.label) == core
                {
                    ids.insert(node.id);
                }
            }
        }
        ids.into_iter()
            .filter(|id| {
                !kb_merges.contains_key(id) && !kb_overrides.get(id).is_some_and(|o| o.deleted)
            })
            .collect()
    }

    pub(super) fn upgrade_unconfirmed_person_to_kb(
        &self,
        clean_name: &str,
        entity_id: EntityId,
        pre_ids: &[String],
    ) {
        let new_id = format!("entity:{entity_id}");
        let mut all_ids: BTreeSet<String> = pre_ids.iter().cloned().collect();
        all_ids.extend(self.collect_unconfirmed_person_ids(clean_name));
        let old_ids: Vec<String> = all_ids.into_iter().filter(|id| id != &new_id).collect();
        if old_ids.is_empty() {
            return;
        }
        let _ = self.kb.redirect_person_node_ids(&old_ids, &new_id, clean_name);
        let _ = self.kb.rewrite_timeline_person_ids(&old_ids, &new_id);
    }

    pub(super) fn list_people(
        &self,
        event: Option<EntityId>,
        after: Option<EntityId>,
        query: &str,
    ) -> Result<DesktopView, UiError> {
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let DesktopView::MemoryGraph { graph } = self.memory_graph(event, after)? else {
            return Err(unavailable());
        };
        let nodes = graph
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect::<BTreeMap<_, _>>();
        let confirmed_meta = self.load_confirmed_people_meta();
        let kb_merges = self.kb.list_merges().unwrap_or_default();
        let kb_merges_with_labels = self.kb.list_merges_with_labels().unwrap_or_default();
        let kb_overrides = self.kb.list_overrides().unwrap_or_default();
        let kb_stored_nodes = self.kb.list_nodes(false).unwrap_or_default();

        let all_confirmed_entities = self
            .modules
            .memory
            .find_entities("", None)
            .unwrap_or_default();
        // Index confirmed Person entities FIRST so `person-mention:` merge targets remap cleanly onto them.
        let mut confirmed_core_ids: BTreeMap<String, String> = BTreeMap::new();
        let is_merged_to_other_entity = |nid: &str| -> bool {
            kb_merges.get(nid).is_some_and(|t| {
                let c = KbStore::resolve_merge_target(&kb_merges, t);
                c != nid && c.starts_with("entity:")
            })
        };
        for node in graph
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Person && (n.entity.is_some() || n.availability == "user_confirmed"))
        {
            if is_merged_to_other_entity(&node.id)
                || kb_overrides.get(&node.id).is_some_and(|ov| ov.deleted)
            {
                continue;
            }
            for raw in [Some(node.label.as_str()), kb_overrides.get(&node.id).and_then(|o| o.title.as_deref())]
                .into_iter()
                .flatten()
            {
                let core = canonical_person_core_lower(raw);
                if !core.is_empty() {
                    confirmed_core_ids.entry(core).or_insert_with(|| node.id.clone());
                }
            }
            if let Some(eid) = node.entity
                && let Ok(entry) = self.modules.memory.resolve_entity(eid)
            {
                let ecore = canonical_person_core_lower(&entry.entity.name);
                if !ecore.is_empty() {
                    confirmed_core_ids.entry(ecore).or_insert_with(|| node.id.clone());
                }
            }
        }
        for entry in &all_confirmed_entities {
            if entry.entity.kind != EntityKind::Person || entry.entity.redirected_to.is_some() {
                continue;
            }
            let nid = format!("entity:{}", entry.entity.id);
            if is_merged_to_other_entity(&nid)
                || kb_overrides.get(&nid).is_some_and(|ov| ov.deleted)
            {
                continue;
            }
            for raw in [Some(entry.entity.name.as_str()), kb_overrides.get(&nid).and_then(|o| o.title.as_deref())]
                .into_iter()
                .flatten()
            {
                let core = canonical_person_core_lower(raw);
                if !core.is_empty() {
                    confirmed_core_ids.entry(core).or_insert_with(|| nid.clone());
                }
            }
        }
        let resolve_target_title = |target_id: &str| -> Option<String> {
            kb_overrides
                .get(target_id)
                .and_then(|ov| ov.title.as_deref())
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    kb_stored_nodes
                        .iter()
                        .find(|sn| sn.id == target_id && sn.kind == "person")
                        .map(|sn| sn.title.clone())
                })
                .or_else(|| {
                    parse_entity_node_id(target_id)
                        .and_then(|eid| self.modules.memory.resolve_entity(eid).ok())
                        .filter(|e| e.entity.kind == EntityKind::Person)
                        .map(|e| e.entity.name)
                })
                .or_else(|| {
                    nodes
                        .get(target_id)
                        .filter(|n| n.kind == NodeKind::Person)
                        .map(|n| n.label.clone())
                })
        };
        let resolve_effective_target = |raw_target: &str| -> String {
            let canon = KbStore::resolve_merge_target(&kb_merges, raw_target);
            if canon.starts_with("person-mention:")
                && let Some(title) = resolve_target_title(&canon)
            {
                let full = title.trim().to_lowercase();
                let core = canonical_person_core_lower(&title);
                if let Some(cid) = confirmed_core_ids
                    .get(&full)
                    .or_else(|| confirmed_core_ids.get(&core))
                {
                    return cid.clone();
                }
            }
            canon
        };
        let insert_merged_name = |map: &mut BTreeMap<String, String>, key: String, target: &str| {
            if key.is_empty() {
                return;
            }
            match map.get_mut(&key) {
                Some(cur) if cur.starts_with("entity:") && !target.starts_with("entity:") => {}
                Some(cur) => *cur = target.to_owned(),
                None => {
                    map.insert(key, target.to_owned());
                }
            }
        };
        let mut merged_labels_by_target: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut merged_name_to_target: BTreeMap<String, String> = BTreeMap::new();
        let mut surviving_merge_targets: BTreeSet<String> = BTreeSet::new();
        for (_, target_id, merged_label) in &kb_merges_with_labels {
            let raw_canon = KbStore::resolve_merge_target(&kb_merges, target_id);
            let canon_target = resolve_effective_target(&raw_canon);
            if kb_overrides.get(&raw_canon).is_some_and(|ov| ov.deleted)
                || kb_overrides.get(&canon_target).is_some_and(|ov| ov.deleted)
            {
                continue;
            }
            surviving_merge_targets.insert(raw_canon);
            surviving_merge_targets.insert(canon_target.clone());
            let clean = merged_label.trim().to_owned();
            if !clean.is_empty() {
                let entry = merged_labels_by_target.entry(canon_target.clone()).or_default();
                if !entry.iter().any(|x| x.eq_ignore_ascii_case(&clean)) {
                    entry.push(clean.clone());
                }
                insert_merged_name(&mut merged_name_to_target, clean.to_lowercase(), &canon_target);
            }
            let (core, _) = parse_person_tokens(merged_label);
            let core_clean = core.trim().to_owned();
            if core_clean.chars().count() >= 2 {
                let entry = merged_labels_by_target.entry(canon_target.clone()).or_default();
                if !entry.iter().any(|x| x.eq_ignore_ascii_case(&core_clean)) {
                    entry.push(core_clean.clone());
                }
                insert_merged_name(&mut merged_name_to_target, core_clean.to_lowercase(), &canon_target);
            }
        }
        // Index persisted KB override & merge-target IDs by canonical core name (fallback across ID drift/upgrades).
        let mut target_ids_by_core: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (nid, ov) in &kb_overrides {
            if ov.deleted || kb_merges.contains_key(nid) {
                continue;
            }
            let is_person = nid.starts_with("person-mention:")
                || ov.kind.as_deref() == Some("person")
                || surviving_merge_targets.contains(nid)
                || parse_entity_node_id(nid).is_some_and(|eid| {
                    self.modules
                        .memory
                        .resolve_entity(eid)
                        .is_ok_and(|e| e.entity.kind == EntityKind::Person)
                });
            if !is_person {
                continue;
            }
            if let Some(title) = &ov.title
                && !title.trim().is_empty()
            {
                let core = canonical_person_core_lower(title);
                if !core.is_empty() {
                    target_ids_by_core.entry(core).or_default().insert(nid.clone());
                }
            }
        }
        for target_id in &surviving_merge_targets {
            if let Some(title) = resolve_target_title(target_id) {
                let core = canonical_person_core_lower(&title);
                if !core.is_empty() {
                    target_ids_by_core
                        .entry(core)
                        .or_default()
                        .insert(target_id.clone());
                }
            }
        }
        let suppressed_by_target = |node_id: &str, target: &str| -> bool {
            if target == node_id {
                return false;
            }
            // Never suppress a confirmed `entity:<uuid>` solely because of a superseded `person-mention:` merge target.
            if node_id.starts_with("entity:") && !target.starts_with("entity:") {
                return false;
            }
            true
        };
        let is_suppressed_person = |node_id: &str, name: &str| -> bool {
            if node_id.starts_with("entity:") {
                if is_merged_to_other_entity(node_id) {
                    return true;
                }
            } else if kb_merges.contains_key(node_id) {
                return true;
            }
            if kb_overrides.get(node_id).is_some_and(|ov| ov.deleted) {
                return true;
            }
            let full_lower = name.trim().to_lowercase();
            if merged_name_to_target
                .get(&full_lower)
                .is_some_and(|t| suppressed_by_target(node_id, t))
            {
                return true;
            }
            let (core, _) = parse_person_tokens(name);
            let core_lower = core.trim().to_lowercase();
            if !core_lower.is_empty()
                && merged_name_to_target
                    .get(&core_lower)
                    .is_some_and(|t| suppressed_by_target(node_id, t))
            {
                return true;
            }
            if node_id.starts_with("person-mention:")
                && !core_lower.is_empty()
                && confirmed_core_ids
                    .get(&core_lower)
                    .is_some_and(|cid| cid != node_id)
            {
                return true;
            }
            false
        };
        let active_graph_person_ids: BTreeSet<String> = graph
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Person && !is_suppressed_person(&n.id, &n.label))
            .map(|n| n.id.clone())
            .collect();
        let mut graph_node_remap: BTreeMap<String, String> = BTreeMap::new();
        for n in graph.nodes.iter().filter(|n| n.kind == NodeKind::Person) {
            let direct = resolve_effective_target(&n.id);
            if suppressed_by_target(&n.id, &direct) {
                graph_node_remap.insert(n.id.clone(), direct);
                continue;
            }
            let full_lower = n.label.trim().to_lowercase();
            let core_lower = canonical_person_core_lower(&n.label);
            if let Some(target) = merged_name_to_target
                .get(&full_lower)
                .or_else(|| merged_name_to_target.get(&core_lower))
                && suppressed_by_target(&n.id, target)
            {
                graph_node_remap.insert(n.id.clone(), target.clone());
            } else if n.id.starts_with("person-mention:")
                && let Some(cid) = confirmed_core_ids.get(&core_lower)
                && cid != &n.id
            {
                graph_node_remap.insert(n.id.clone(), cid.clone());
            }
        }
        let apply_kb_person_meta = |item: &mut PersonDirectoryEntry| {
            let initial_core = canonical_person_core_lower(&item.name);
            if let Some(ov) = kb_overrides.get(&item.node)
                && !ov.deleted
            {
                if let Some(title) = &ov.title
                    && !title.trim().is_empty()
                {
                    item.name = title.trim().to_owned();
                }
                if let Some(aliases) = &ov.aliases {
                    push_alias_unique(&mut item.addresses, &item.name, aliases.clone());
                }
                if let Some(id_val) = &ov.identity
                    && !id_val.trim().is_empty()
                {
                    item.identity = Some(id_val.trim().to_owned());
                }
                if let Some(role_val) = &ov.role
                    && !role_val.trim().is_empty()
                {
                    item.project_role = Some(role_val.trim().to_owned());
                }
            }
            if let Some(merged_lbls) = merged_labels_by_target.get(&item.node) {
                push_alias_unique(&mut item.addresses, &item.name, merged_lbls.clone());
            }
            // Canonical core-name fallback: merge persisted KB overrides & merged aliases whose
            // target normalized core name matches this person (survives single-file deletion & ID drift!).
            let final_core = canonical_person_core_lower(&item.name);
            let mut lookup_cores = vec![final_core];
            if !initial_core.is_empty() && !lookup_cores.contains(&initial_core) {
                lookup_cores.push(initial_core);
            }
            for core_key in lookup_cores {
                if let Some(alt_ids) = target_ids_by_core.get(&core_key) {
                    for alt_id in alt_ids {
                        if alt_id == &item.node || active_graph_person_ids.contains(alt_id) {
                            continue;
                        }
                        if let Some(ov) = kb_overrides.get(alt_id)
                            && !ov.deleted
                        {
                            if let Some(aliases) = &ov.aliases {
                                push_alias_unique(&mut item.addresses, &item.name, aliases.clone());
                            }
                            if item.identity.is_none()
                                && let Some(id_val) = &ov.identity
                                && !id_val.trim().is_empty()
                            {
                                item.identity = Some(id_val.trim().to_owned());
                            }
                            if item.project_role.is_none()
                                && let Some(role_val) = &ov.role
                                && !role_val.trim().is_empty()
                            {
                                item.project_role = Some(role_val.trim().to_owned());
                            }
                        }
                        if let Some(merged_lbls) = merged_labels_by_target.get(alt_id) {
                            push_alias_unique(&mut item.addresses, &item.name, merged_lbls.clone());
                        }
                    }
                }
            }
            let canon_lower = item.name.trim().to_lowercase();
            item.addresses
                .retain(|a| !a.trim().is_empty() && a.trim().to_lowercase() != canon_lower);
        };

        let query = query.trim().to_lowercase();
        let mut items = vec![];
        for node in graph
            .nodes
            .iter()
            .filter(|node| node.kind == NodeKind::Person)
        {
            if is_suppressed_person(&node.id, &node.label) {
                continue;
            }
            let mut equiv_ids: BTreeSet<String> = BTreeSet::from([node.id.clone()]);
            let node_core = canonical_person_core_lower(&node.label);
            if let Some(alt_ids) = target_ids_by_core.get(&node_core) {
                for alt_id in alt_ids {
                    if !active_graph_person_ids.contains(alt_id) {
                        equiv_ids.insert(alt_id.clone());
                    }
                }
            }
            if let Some(ov) = kb_overrides.get(&node.id)
                && let Some(title) = &ov.title
                && !title.trim().is_empty()
            {
                let ov_core = canonical_person_core_lower(title);
                if let Some(alt_ids) = target_ids_by_core.get(&ov_core) {
                    for alt_id in alt_ids {
                        if !active_graph_person_ids.contains(alt_id) {
                            equiv_ids.insert(alt_id.clone());
                        }
                    }
                }
            }
            let mut seen_links = BTreeSet::new();
            let links = graph
                .edges
                .iter()
                .filter_map(|edge| {
                    let resolve_end = |id: &str| -> String {
                        let first = resolve_effective_target(id);
                        graph_node_remap
                            .get(&first)
                            .map(|t| resolve_effective_target(t))
                            .unwrap_or(first)
                    };
                    let from_canon = resolve_end(&edge.from);
                    let to_canon = resolve_end(&edge.to);
                    let peer = if equiv_ids.contains(&from_canon) {
                        to_canon
                    } else if equiv_ids.contains(&to_canon) {
                        from_canon
                    } else {
                        return None;
                    };
                    if equiv_ids.contains(&peer) || !seen_links.insert((peer.clone(), edge.relation)) {
                        return None;
                    }
                    let target = nodes.get(peer.as_str())?;
                    Some(PersonRelationship {
                        node: peer,
                        kind: target.kind,
                        label: target.label.clone(),
                        relation: edge.relation,
                        status: edge.status.clone(),
                    })
                })
                .take(30)
                .collect::<Vec<_>>();
            let mut item = if let Some(person) = node.entity {
                let Ok(entry) = self.modules.memory.resolve_entity(person) else {
                    continue;
                };
                if node.revision.as_ref() != Some(&entry.revision) {
                    return Err(unavailable());
                }
                let voice = self.speaker_voice.profile_for_person(person);
                let voice_state = match &voice {
                    Ok(Some(_)) => "registered",
                    Ok(None) => "not_registered",
                    Err(_) => "unavailable",
                };
                let (saved_identity, saved_role) = confirmed_meta
                    .get(&person.to_string())
                    .cloned()
                    .unwrap_or((None, None));
                PersonDirectoryEntry {
                    node: node.id.clone(),
                    person: Some(person),
                    name: entry.entity.name,
                    addresses: entry.entity.aliases,
                    identity: saved_identity,
                    project_role: saved_role,
                    evidence: None,
                    voice: voice_state.into(),
                    voice_revision: voice.ok().flatten(),
                    links,
                }
            } else {
                let candidates = self.source_people(node);
                let Some(candidate) = candidates
                    .iter()
                    .find(|entry| entry.variant_key == node.id || entry.proof_key == node.id)
                    .or_else(|| candidates.iter().find(|entry| entry.node_key == node.id))
                    .cloned()
                else {
                    continue;
                };
                let mut addresses: Vec<String> = candidate.mention.address.into_iter().collect();
                let mut identity = candidate.mention.identity;
                let mut project_role = candidate.mention.project_role;
                let mut excerpts: Vec<String> = vec![candidate.excerpt];
                let compat = |a: Option<&str>, b: Option<&str>| a.is_none() || b.is_none() || a == b;
                for link in &links {
                    if let Some(target) = nodes.get(link.node.as_str())
                        && target.source.is_some()
                    {
                        for extra in self.source_people(target) {
                            if extra.mention.name == candidate.mention.name
                                && compat(identity.as_deref(), extra.mention.identity.as_deref())
                                && compat(
                                    project_role.as_deref(),
                                    extra.mention.project_role.as_deref(),
                                )
                            {
                                if identity.is_none() && extra.mention.identity.is_some() {
                                    identity = extra.mention.identity;
                                }
                                if project_role.is_none() && extra.mention.project_role.is_some() {
                                    project_role = extra.mention.project_role;
                                }
                                if let Some(addr) = extra.mention.address
                                    && !addresses.contains(&addr)
                                {
                                    addresses.push(addr);
                                }
                                if !excerpts.contains(&extra.excerpt) && excerpts.len() < 4 {
                                    excerpts.push(extra.excerpt);
                                }
                            }
                        }
                    }
                }
                PersonDirectoryEntry {
                    node: node.id.clone(),
                    person: None,
                    name: candidate.mention.name,
                    addresses,
                    identity,
                    project_role,
                    evidence: Some(excerpts.join("\n")),
                    voice: "needs_confirmation".into(),
                    voice_revision: None,
                    links,
                }
            };
            apply_kb_person_meta(&mut item);
            if query.is_empty()
                || item.name.to_lowercase().contains(&query)
                || item
                    .addresses
                    .iter()
                    .any(|name| name.to_lowercase().contains(&query))
            {
                items.push(item);
            }
        }
        // Also surface confirmed Person entities (including saved Owner profile) not already in the graph slice.
        let existing_entities: BTreeSet<EntityId> =
            items.iter().filter_map(|item| item.person).collect();
        let existing_confirmed_names: BTreeSet<String> = items
            .iter()
            .filter(|item| item.person.is_some())
            .map(|item| item.name.trim().to_lowercase())
            .collect();
        let owner_id = self.profile.identity().owner;
        let mut extra_entities = Vec::new();
        if !existing_entities.contains(&owner_id)
            && let Ok(Some(owner)) = self.modules.memory.entity_if_present(owner_id)
            && owner.entity.kind == EntityKind::Person
            && owner.entity.redirected_to.is_none()
            && !existing_confirmed_names.contains(&owner.entity.name.trim().to_lowercase())
            && !is_suppressed_person(&format!("entity:{}", owner.entity.id), &owner.entity.name)
        {
            extra_entities.push((owner, true));
        }
        for entry in all_confirmed_entities {
            if entry.entity.kind == EntityKind::Person
                && entry.entity.redirected_to.is_none()
                && entry.entity.id != owner_id
                && !existing_entities.contains(&entry.entity.id)
                && !existing_confirmed_names.contains(&entry.entity.name.trim().to_lowercase())
                && !is_suppressed_person(&format!("entity:{}", entry.entity.id), &entry.entity.name)
            {
                extra_entities.push((entry, false));
            }
        }
        for (entry, is_owner) in extra_entities {
            let voice = self.speaker_voice.profile_for_person(entry.entity.id);
            let voice_state = match &voice {
                Ok(Some(_)) => "registered",
                Ok(None) => "not_registered",
                Err(_) => "unavailable",
            };
            let (saved_identity, saved_role) = confirmed_meta
                .get(&entry.entity.id.to_string())
                .cloned()
                .unwrap_or((None, None));
            let mut item = PersonDirectoryEntry {
                node: format!("entity:{}", entry.entity.id),
                person: Some(entry.entity.id),
                name: entry.entity.name,
                addresses: entry.entity.aliases,
                identity: saved_identity.or_else(|| is_owner.then(|| "本人档案".into())),
                project_role: saved_role,
                evidence: None,
                voice: voice_state.into(),
                voice_revision: voice.ok().flatten(),
                links: vec![],
            };
            apply_kb_person_meta(&mut item);
            if !query.is_empty()
                && !item.name.to_lowercase().contains(&query)
                && !item
                    .addresses
                    .iter()
                    .any(|alias| alias.to_lowercase().contains(&query))
            {
                continue;
            }
            items.push(item);
        }
        // Also surface manually created KB Person nodes not merged away
        let existing_node_ids: BTreeSet<String> = items.iter().map(|i| i.node.clone()).collect();
        for sn in kb_stored_nodes {
            if sn.kind != "person"
                || sn.deleted
                || existing_node_ids.contains(&sn.id)
                || is_suppressed_person(&sn.id, &sn.title)
            {
                continue;
            }
            let mut item = PersonDirectoryEntry {
                node: sn.id.clone(),
                person: None,
                name: sn.title,
                addresses: sn.aliases,
                identity: sn.identity,
                project_role: sn.role,
                evidence: None,
                voice: "not_registered".into(),
                voice_revision: None,
                links: vec![],
            };
            apply_kb_person_meta(&mut item);
            if query.is_empty()
                || item.name.to_lowercase().contains(&query)
                || item
                    .addresses
                    .iter()
                    .any(|alias| alias.to_lowercase().contains(&query))
            {
                items.push(item);
            }
        }
        items.sort_by(|left, right| left.name.cmp(&right.name).then(left.node.cmp(&right.node)));
        let mut seen_person_nodes = BTreeSet::new();
        items.retain(|item| seen_person_nodes.insert(item.node.clone()));
        if !self.profile.policy().cache_is_current(&stamp)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(unavailable());
        }
        Ok(DesktopView::PersonDirectory {
            items,
            next: graph.next,
            truncated: graph.truncated,
        })
    }
}
