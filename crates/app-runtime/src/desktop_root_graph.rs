//! Current owner ports only. No retained graph cache or private-table access.
use super::*;
use memoweave_memory_graph::*;
use crate::graph_paths::work_relation;
use std::collections::{BTreeMap, BTreeSet};

fn text(value: &str) -> String {
    value.chars().take(256).collect()
}
pub(super) fn time(value: &OccurrenceTime) -> String {
    match value {
        OccurrenceTime::Known { at } => at
            .utc
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        OccurrenceTime::Interval { range } => range
            .start
            .utc
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        OccurrenceTime::Unknown { .. } => "原始时间未知".into(),
    }
}
pub(super) fn resolve_source_availability(
    raw_available: bool,
    visual_tag: Option<&'static str>,
) -> &'static str {
    if visual_tag == Some("keyframe_and_summary") {
        "keyframe_and_summary"
    } else if raw_available {
        "original_available"
    } else if let Some(v) = visual_tag {
        v
    } else {
        "text_only"
    }
}
impl DesktopRoot {
    pub(super) fn source_visual_availability(&self) -> BTreeMap<String, &'static str> {
        let mut map: BTreeMap<String, &'static str> = BTreeMap::new();
        let Ok(entries) = self.kb.list_timeline_entries(false) else {
            return map;
        };
        let Ok(visuals) = self.perception.list_event_visuals() else {
            return map;
        };
        let kf_dir = self.perception.keyframes_dir();
        for entry in &entries {
            let Some(vis) = visuals.get(&entry.id.to_string()) else {
                continue;
            };
            let has_kf = vis.keyframe_rel.as_deref().is_some_and(|rel| {
                crate::perception_policy::validate_and_resolve_keyframe_path(&kf_dir, rel).is_ok()
            });
            let is_done = vis.visual_status == "done";
            if !has_kf && !is_done {
                continue;
            }
            let has_summary = vis
                .visual_summary
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            let tag = if has_summary {
                "keyframe_and_summary"
            } else {
                "keyframe_available"
            };
            for sr in entry.all_source_refs() {
                let k = sr.idempotency_key();
                if tag == "keyframe_and_summary" || !map.contains_key(&k) {
                    map.insert(k, tag);
                }
            }
        }
        map
    }
    pub(super) fn memory_neighborhood(
        &self,
        event: Option<EntityId>,
        after: Option<EntityId>,
        anchor: &str,
        hops: u8,
    ) -> Result<DesktopView, UiError> {
        if anchor.is_empty() || anchor.len() > 256 || !(1..=2).contains(&hops) {
            return Err(unavailable());
        }
        // A focus is only a neighborhood of the current owner-provided page.
        // It is not an ID lookup, new authority, or an unbounded library scan.
        let DesktopView::MemoryGraph { graph: mut base } = self.memory_graph(event, after)? else {
            return Err(unavailable());
        };
        let seed = base.nodes.iter().find(|node| node.id == anchor).cloned().ok_or_else(unavailable)?;
        let anchors: BTreeSet<_> = base.nodes.iter().map(|node| node.id.clone()).collect();
        let current = || {
            self.profile.policy().cache_stamp().ok()
                .filter(|s| s.epochs.deletion == self.lifecycle.deletion_epoch()
                    && self.profile.memory_allowed(Stage::QueryDisplay))
                .map(|s| s.epochs)
        };
        let epochs = base.epochs.clone();
        let neighbor_budget = self.extend_graph_neighbors(&mut base, &seed, hops,
            &|| current().as_ref() == Some(&epochs))?;
        let mut graph = project_neighborhood(
            base.epochs,
            base.nodes,
            base.edges,
            Some(anchor),
            100,
            hops,
            |_| true,
            current,
        )
        .map_err(|_| unavailable())?;
        graph.truncated |= base.truncated || neighbor_budget;
        graph.gaps.extend(base.gaps);
        if neighbor_budget {
            graph.gaps.push(GraphGap::QueryBudget);
        }
        graph.gaps.sort_unstable();
        graph.gaps.dedup();
        graph.anchors = graph.nodes.iter().filter(|node| anchors.contains(&node.id))
            .map(|node| node.id.clone()).collect();
        // A focus does not advance the underlying owner page.
        graph.next = None;
        Ok(DesktopView::MemoryGraph { graph })
    }

    pub(super) fn memory_graph(
        &self,
        event: Option<EntityId>,
        after: Option<EntityId>,
    ) -> Result<DesktopView, UiError> {
        if let Some(id) = event
            && let Some(graph) = self.import_activities.graph(id)?
        {
            return Ok(DesktopView::MemoryGraph {
                graph: self.expand_memory_graph(graph)?,
            });
        }
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let current = || {
            self.profile
                .policy()
                .cache_stamp()
                .ok()
                .filter(|s| {
                    s.epochs.deletion == self.lifecycle.deletion_epoch()
                        && self.profile.memory_allowed(Stage::QueryDisplay)
                })
                .map(|s| s.epochs)
        };
        if current().as_ref() != Some(&stamp.epochs) {
            return Err(unavailable());
        }
        let mut nodes = BTreeMap::new();
        let mut edges = vec![];
        let mut edge_keys = BTreeSet::new();
        let mut work_links = BTreeSet::new();
        let mut native_partial = false;
        if event.is_none() && after.is_none() {
            let native = self.import_activities.overview()?;
            native_partial = native.truncated;
            for node in native.nodes {
                nodes.insert(node.id.clone(), node);
            }
            edges.extend(native.edges);
        }
        let (episodes, next, events) = if let Some(id) = event {
            let record = self
                .modules
                .outcomes
                .event(id, &UseScope::LongTerm, &stamp.epochs)
                .map_err(|_| unavailable())?;
            let episode = self
                .modules
                .episodes
                .episode(record.event.episode_id, &UseScope::LongTerm)
                .map_err(|_| unavailable())?;
            (vec![episode], None, vec![record])
        } else {
            let page = self
                .modules
                .episodes
                .long_term_page(after, 24)
                .map_err(|_| unavailable())?;
            let episode_ids = page.items.iter().map(|ep| ep.record.episode.id).collect::<Vec<_>>();
            let (events, partial) = self.modules.outcomes
                .long_term_events_for_episodes(&episode_ids, &stamp.epochs)
                .map_err(|_| unavailable())?;
            native_partial |= partial;
            (page.items, page.next, events)
        };
        // Exclude synthetic report-basis events/episodes created solely for report enumeration
        // so generating a report draft NEVER pollutes Graph with duplicate `事件 资料记录：...`
        // nodes or fake `观察 原话与窗口观察` nodes!
        let is_synthetic_report_event = |record: &memoweave_understanding::outcomes::WorkEventRecord| {
            record.event.origin == memoweave_understanding::ObservationOrigin::ImportedMaterial
                && record.event.level == memoweave_understanding::EvidenceLevel::Reported
                && record.event.model_generated
                && record.contribution.extent.starts_with("资料记录")
        };
        let synthetic_report_episodes: BTreeSet<EntityId> = if event.is_some() {
            BTreeSet::new()
        } else {
            events
                .iter()
                .filter(|record| is_synthetic_report_event(record))
                .map(|record| record.event.episode_id)
                .collect()
        };
        let events: Vec<_> = if event.is_some() {
            events
        } else {
            events
                .into_iter()
                .filter(|record| !is_synthetic_report_event(record))
                .collect()
        };
        let mut events_by_episode: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for record in &events {
            let id_key = format!("event:{}", record.id);
            events_by_episode.entry(record.event.episode_id).or_default().push(record.id);
            let event_time_label = match &record.occurred {
                OccurrenceTime::Unknown { .. } => super::observations::observation_time_label(
                    &self.modules.sources,
                    &record.occurred,
                    &record.supporting_evidence(),
                ),
                other => time(other),
            };
            nodes.insert(
                id_key.clone(),
                GraphNode {
                    id: id_key.clone(),
                    kind: NodeKind::Event,
                    label: text(&record.contribution.extent),
                    entity: Some(record.id),
                    source: None,
                    revision: None,
                    time_label: Some(event_time_label),
                    availability: "available".into(),
                },
            );
            for (entity, kind, relation) in [
                (record.event.actor, NodeKind::Person, Relation::Participant),
                (record.event.project, NodeKind::Project, Relation::Project),
            ] {
                if let Some(id) = entity
                    && let Ok(entry) = self.modules.memory.resolve_entity(id)
                {
                    let target = format!("entity:{}", entry.entity.id);
                    nodes.insert(
                        target.clone(),
                        GraphNode {
                            id: target.clone(),
                            kind,
                            label: text(&entry.entity.name),
                            entity: Some(entry.entity.id),
                            source: None,
                            revision: Some(entry.revision),
                            time_label: None,
                            availability: "available".into(),
                        },
                    );
                    edges.push(EvidenceEdge {
                        from: id_key.clone(),
                        to: target,
                        relation,
                        evidence_key: record.current_token(),
                        status: "owner_verified".into(),
                    });
                }
            }
        }
        for record in &events {
            let source = format!("event:{}", record.id);
            for link in &record.command.links {
                let target = format!("event:{}", link.previous);
                let relation = work_relation(&link.relation);
                if nodes.contains_key(&target)
                    && work_links.insert((record.id, link.previous, relation))
                {
                    edges.push(EvidenceEdge {
                        from: source.clone(),
                        to: target,
                        relation,
                        evidence_key: record.current_token(),
                        status: "owner_verified".into(),
                    });
                }
            }
        }
        let visual_by_source = self.source_visual_availability();
        for ep in episodes {
            let id = ep.record.episode.id;
            let key = format!("observation:{id}");
            let is_synthetic_ep = synthetic_report_episodes.contains(&id);
            let mut resolved_sources = Vec::new();
            native_partial |= ep.record.episode.observations.len() > 64;
            for reference in ep.record.episode.observations.iter().take(64) {
                let Ok(source) = self
                    .modules
                    .sources
                    .current(&reference.source, &UseScope::LongTerm)
                else {
                    continue;
                };
                if self
                    .modules
                    .sources
                    .resolve(reference, &UseScope::LongTerm)
                    .is_err()
                {
                    continue;
                }
                resolved_sources.push(source);
            }
            let all_imported_docs = !resolved_sources.is_empty()
                && resolved_sources
                    .iter()
                    .all(|s| s.kind == SourceKind::ImportedDocument);
            // GTFUNC-R16-07: Never fabricate fake `观察 原话与窗口观察` nodes for synthetic
            // imported-document report wrappers or auto-observed imported documents when no
            // audio/screen capture or user-verified work event occurred!
            // Still expose the underlying readable Document source nodes cleanly.
            let has_non_synthetic_event = events_by_episode
                .get(&id)
                .is_some_and(|list| !list.is_empty());
            let emit_observation_node =
                !(all_imported_docs && (is_synthetic_ep || !has_non_synthetic_event));
            if emit_observation_node {
                let obs_label = super::observations::descriptive_observation_label(
                    &self.modules.sources,
                    &ep.record.episode.observations,
                    "原话与窗口观察",
                );
                nodes.insert(
                    key.clone(),
                    GraphNode {
                        id: key.clone(),
                        kind: NodeKind::Observation,
                        label: text(&obs_label),
                        entity: Some(id),
                        source: None,
                        revision: None,
                        time_label: Some(super::observations::observation_time_label(
                            &self.modules.sources,
                            &ep.record.episode.occurred,
                            &ep.record.episode.observations,
                        )),
                        availability: "available".into(),
                    },
                );
                for event in events_by_episode.get(&id).into_iter().flatten() {
                    edges.push(EvidenceEdge {
                        from: format!("event:{event}"),
                        to: key.clone(),
                        relation: Relation::Evidence,
                        evidence_key: format!("episode:{id}:{}", ep.record.revision),
                        status: "observed".into(),
                    });
                }
            }
            for source in resolved_sources {
                let target = format!("source:{}", source.source.idempotency_key());
                let kind = match source.kind {
                    SourceKind::Screen | SourceKind::ImportedImage => NodeKind::Image,
                    SourceKind::Microphone
                    | SourceKind::SystemAudio
                    | SourceKind::ImportedAudio => NodeKind::Audio,
                    SourceKind::ImportedDocument | SourceKind::AgentArtifact => NodeKind::Document,
                    _ => NodeKind::Source,
                };
                let vis = visual_by_source
                    .get(&source.source.idempotency_key())
                    .copied();
                let source_time = super::observations::source_time_label(
                    &self.modules.sources,
                    &source.time.occurred,
                    &source.source,
                );
                nodes.entry(target.clone()).or_insert_with(|| GraphNode {
                    id: target.clone(),
                    kind,
                    label: text(&source.display_name),
                    entity: Some(source.revision.entity_id),
                    source: Some(source.source),
                    revision: Some(source.revision.clone()),
                    time_label: Some(source_time),
                    availability: resolve_source_availability(
                        source.availability.raw == Availability::Available,
                        vis,
                    )
                    .into(),
                });
                if emit_observation_node && edge_keys.insert((key.clone(), target.clone())) {
                    edges.push(EvidenceEdge {
                        from: key.clone(),
                        to: target,
                        relation: Relation::ObservedIn,
                        evidence_key: source.revision.revision_id.to_string(),
                        status: "observed".into(),
                    });
                }
                if nodes.len() >= 300 {
                    native_partial = true;
                    break;
                }
            }
            if nodes.len() >= 300 {
                break;
            }
        }
        let center = event.map(|id| format!("event:{id}"));
        let mut graph = project(
            stamp.epochs,
            nodes.into_values().collect(),
            edges,
            center.as_deref(),
            100,
            |_| true,
            current,
        )
        .map_err(|_| unavailable())?;
        graph.next = next;
        graph.truncated |= next.is_some() || native_partial;
        if next.is_some() || native_partial {
            graph.gaps.push(GraphGap::OwnerPage);
        }
        Ok(DesktopView::MemoryGraph {
            graph: self.expand_memory_graph(graph)?,
        })
    }
}
