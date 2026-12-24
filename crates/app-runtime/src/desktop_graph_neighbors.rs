use super::{
    graph::time,
    graph_memory::{fact_node, fact_state},
    *,
};
use crate::graph_paths::{WorkNeighborhoodQuery, facts_for_sources, work_neighborhood};
use memoweave_memory_graph::{EvidenceEdge, GraphNode, GraphSlice, NodeKind, Relation};
use std::collections::{BTreeMap, BTreeSet};

impl DesktopRoot {
    pub(super) fn extend_graph_neighbors(
        &self,
        base: &mut GraphSlice,
        seed: &GraphNode,
        hops: u8,
        live: &dyn Fn() -> bool,
    ) -> Result<bool, UiError> {
        if !live() {
            return Err(unavailable());
        }
        let scope = UseScope::LongTerm;
        let at = now();
        let mut nodes: BTreeMap<_, _> = std::mem::take(&mut base.nodes)
            .into_iter()
            .map(|node| (node.id.clone(), node))
            .collect();
        let visual_by_source = self.source_visual_availability();
        let mut partial = false;
        if seed.kind == NodeKind::Event
            && let Some(id) = seed.entity
            && let Ok(event) = self.modules.outcomes.event(id, &scope, &base.epochs)
        {
            let neighbors = work_neighborhood(
                &self.modules.outcomes,
                WorkNeighborhoodQuery {
                    start: id,
                    at: &at,
                    epochs: &base.epochs,
                    hops,
                    live,
                    readable: &|record| record.event.project == event.event.project,
                },
            )
            .map_err(|_| unavailable())?;
            partial |= neighbors.truncated;
            for record in neighbors.records.values() {
                let id = format!("event:{}", record.id);
                nodes.entry(id.clone()).or_insert_with(|| GraphNode {
                    id: id.clone(),
                    kind: NodeKind::Event,
                    label: record.contribution.extent.chars().take(256).collect(),
                    entity: Some(record.id),
                    source: None,
                    revision: None,
                    time_label: Some(time(&record.occurred)),
                    availability: "available".into(),
                });
                let evidence = record.supporting_evidence();
                partial |= evidence.len() > 8;
                for reference in evidence.iter().take(8) {
                    if let Some(source) =
                        self.add_graph_source(&mut nodes, reference, &visual_by_source)
                    {
                        base.edges.push(EvidenceEdge {
                            from: id.clone(),
                            to: source,
                            relation: Relation::Evidence,
                            evidence_key: record.current_token(),
                            status: "owner_verified".into(),
                        });
                    }
                }
            }
            for link in neighbors.links {
                base.edges.push(EvidenceEdge {
                    from: format!("event:{}", link.from),
                    to: format!("event:{}", link.to),
                    relation: link.relation,
                    evidence_key: neighbors.records[&link.from].current_token(),
                    status: "owner_verified".into(),
                });
            }
        } else if seed.kind != NodeKind::Person {
            let facts = if let Some(source) = &seed.source {
                let page = facts_for_sources(
                    &self.modules.memory,
                    std::slice::from_ref(source),
                    &at,
                    24,
                    |_| true,
                )
                .map_err(|_| unavailable())?;
                partial |= page.truncated;
                page.items
            } else {
                self.graph_fact(seed)?.into_iter().collect()
            };
            for fact in facts {
                let node = fact_node(&fact);
                let id = node.id.clone();
                nodes.entry(id.clone()).or_insert(node);
                let status = fact_state(&fact);
                let relation = if status == "user_confirmed" {
                    Relation::ConfirmedFact
                } else {
                    Relation::CandidateFact
                };
                let evidence = &fact.claim.body.evidence;
                partial |= evidence.len() > 16;
                for reference in evidence.iter().take(16) {
                    if let Some(source) =
                        self.add_graph_source(&mut nodes, reference, &visual_by_source)
                    {
                        base.edges.push(EvidenceEdge {
                            from: source,
                            to: id.clone(),
                            relation,
                            evidence_key: fact.claim.revision.revision_id.to_string(),
                            status: status.into(),
                        });
                    }
                }
            }
        }
        let mut unique = BTreeSet::new();
        base.edges.retain(|e| {
            unique.insert((
                e.from.clone(),
                e.to.clone(),
                e.relation,
                e.evidence_key.clone(),
            ))
        });
        base.nodes = nodes.into_values().collect();
        if !live() {
            return Err(unavailable());
        }
        Ok(partial)
    }

    fn add_graph_source(
        &self,
        nodes: &mut BTreeMap<String, GraphNode>,
        reference: &EvidenceRef,
        visual_by_source: &BTreeMap<String, &'static str>,
    ) -> Option<String> {
        let scope = UseScope::LongTerm;
        let resolved = self.modules.sources.resolve(reference, &scope).ok()?;
        let record = self
            .modules
            .sources
            .current(&reference.source, &scope)
            .ok()?;
        if resolved.current_revision != record.revision {
            return None;
        }
        let id = format!("source:{}", reference.source.idempotency_key());
        nodes.entry(id.clone()).or_insert_with(|| GraphNode {
            id: id.clone(),
            kind: match record.kind {
                SourceKind::Screen | SourceKind::ImportedImage => NodeKind::Image,
                SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio => {
                    NodeKind::Audio
                }
                SourceKind::ImportedDocument | SourceKind::AgentArtifact => NodeKind::Document,
                _ => NodeKind::Source,
            },
            label: record.display_name.chars().take(256).collect(),
            entity: Some(record.revision.entity_id),
            source: Some(record.source),
            revision: Some(record.revision),
            time_label: Some(super::observations::source_time_label(
                &self.modules.sources,
                &record.time.occurred,
                &reference.source,
            )),
            availability: super::graph::resolve_source_availability(
                record.availability.raw == Availability::Available,
                visual_by_source
                    .get(&reference.source.idempotency_key())
                    .copied(),
            )
            .into(),
        });
        Some(id)
    }
}
