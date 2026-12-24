//! Read only through a current graph selection. Media handles bind the actual
//! graph node, current source, POL epochs and two-minute native lifetime.
use super::graph_memory::fact_state;
use super::*;
use crate::event_details::{EventDetailService, availability, stable_id, unit_label};
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_memory::{BusinessValidity, FactView};
use memoweave_memory_graph::{EvidenceEdge, GraphNode, GraphSlice, NodeKind};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use zeroize::Zeroizing;

#[derive(Clone, serde::Serialize)]
enum GraphTarget {
    Node(String),
    Edge(EvidenceEdge),
}

#[derive(Clone)]
struct GraphRead {
    event: Option<EntityId>,
    after: Option<EntityId>,
    focus: Option<GraphFocus>,
    target: GraphTarget,
}

#[derive(Clone)]
pub(super) struct GraphMedia {
    read: GraphRead,
    source: SourceRef,
    revision: RevisionRef,
    epochs: Epochs,
    mime: String,
    expires_ms: i64,
}

type SourceSelection = BTreeMap<String, (SourceRef, Vec<EvidenceRef>)>;

struct GraphSources {
    sources: Vec<DetailSource>,
    frames: Vec<(SourceRef, RevisionRef, SourceAvailability)>,
    handles: Vec<(RunId, GraphMedia)>,
    truncated: bool,
}

fn select_reference(selected: &mut SourceSelection, reference: &EvidenceRef) {
    selected
        .entry(reference.source.idempotency_key())
        .or_insert_with(|| (reference.source.clone(), vec![]))
        .1
        .push(reference.clone());
}

fn fail() -> UiError {
    error(
        "graph_node_changed",
        "这条记忆或来源已变化，请刷新图谱后重新核对。",
    )
}
fn source_original_time(
    sources: &SourceStore,
    source: &SourceRef,
    time: &OccurrenceTime,
) -> String {
    match time {
        OccurrenceTime::Known { at } => at.utc.to_rfc3339(),
        OccurrenceTime::Interval { range } => format!(
            "{} — {}",
            range.start.utc.to_rfc3339(),
            range.end.utc.to_rfc3339()
        ),
        OccurrenceTime::Unknown { .. } => {
            if let Some(m_at) = sources.imported_modified_at(source)
                && m_at.utc.timestamp_millis() >= crate::folder_organizer::MIN_VALID_WORK_MS
            {
                format!(
                    "{}（文件修改时间）",
                    m_at.utc
                        .with_timezone(&chrono_tz::Asia::Shanghai)
                        .format("%Y-%m-%d %H:%M")
                )
            } else {
                "原始发生时间未知".into()
            }
        }
    }
}
fn bounds(locator: Option<&EvidenceLocator>) -> (Option<u64>, Option<u64>) {
    match locator {
        Some(EvidenceLocator::Audio {
            start_sample,
            end_sample,
            sample_rate,
            ..
        }) if *sample_rate > 0 => (
            Some(start_sample.saturating_mul(1000) / u64::from(*sample_rate)),
            Some(end_sample.saturating_mul(1000) / u64::from(*sample_rate)),
        ),
        _ => (None, None),
    }
}
impl DesktopRoot {
    fn selected_graph(&self, read: &GraphRead) -> Result<GraphSlice, UiError> {
        let view = if let Some(focus) = &read.focus {
            self.memory_neighborhood(read.event, read.after, &focus.node, focus.hops)?
        } else {
            self.memory_graph(read.event, read.after)?
        };
        match view {
            DesktopView::MemoryGraph { graph } => Ok(graph),
            _ => Err(fail()),
        }
    }

    fn graph_selection(&self, read: &GraphRead, id: &str) -> Result<(GraphNode, Epochs), UiError> {
        if id.is_empty() || id.len() > 256 {
            return Err(fail());
        }
        let graph = self.selected_graph(read)?;
        Ok((
            graph
                .nodes
                .into_iter()
                .find(|n| n.id == id)
                .ok_or_else(fail)?,
            graph.epochs,
        ))
    }
    fn selected_edge(
        &self,
        read: &GraphRead,
        edge: &EvidenceEdge,
    ) -> Result<(GraphNode, GraphNode, Epochs), UiError> {
        let graph = self.selected_graph(read)?;
        if !graph.edges.contains(edge) {
            return Err(fail());
        }
        let from = graph
            .nodes
            .iter()
            .find(|node| node.id == edge.from)
            .ok_or_else(fail)?;
        let to = graph
            .nodes
            .iter()
            .find(|node| node.id == edge.to)
            .ok_or_else(fail)?;
        Ok((from.clone(), to.clone(), graph.epochs))
    }

    pub(super) fn graph_fact(&self, node: &GraphNode) -> Result<Option<FactView>, UiError> {
        if node.kind != NodeKind::Fact {
            return Ok(None);
        }
        self.modules
            .memory
            .current_source_fact(node.revision.as_ref().ok_or_else(fail)?, &now())
            .map(Some)
            .map_err(|_| fail())
    }
    pub(super) fn read_graph_node(
        &self,
        event: Option<EntityId>,
        after: Option<EntityId>,
        id: &str,
        focus: Option<&GraphFocus>,
    ) -> Result<DesktopView, UiError> {
        self.read_graph_node_observed(event, after, id, focus, &mut |_| {})
    }
    fn read_graph_node_observed(
        &self,
        event: Option<EntityId>,
        after: Option<EntityId>,
        id: &str,
        focus: Option<&GraphFocus>,
        observe: &mut dyn FnMut(&GraphNode),
    ) -> Result<DesktopView, UiError> {
        let read = GraphRead {
            event,
            after,
            focus: focus.cloned(),
            target: GraphTarget::Node(id.into()),
        };
        let graph = self.selected_graph(&read)?;
        let Some(node) = graph.nodes.iter().find(|n| n.id == id).cloned() else {
            return self.read_kb_graph_node(&read, &graph, id);
        };
        let epochs = graph.epochs.clone();
        let fact = self.graph_fact(&node)?;
        let mut selected = SourceSelection::new();
        if let Some(fact) = &fact {
            for reference in &fact.claim.body.evidence {
                select_reference(&mut selected, reference);
            }
        } else if let Some(source) = &node.source {
            selected.insert(source.idempotency_key(), (source.clone(), vec![]));
        }
        // Preserve ALL supporting source documents for Person nodes (both confirmed & unconfirmed)
        // so verifying a person NEVER drops their `来源依据` links!
        if matches!(node.kind, NodeKind::Person | NodeKind::Project) {
            for edge in &graph.edges {
                let peer_id = if edge.from == node.id {
                    &edge.to
                } else if edge.to == node.id {
                    &edge.from
                } else {
                    continue;
                };
                if let Some(peer) = graph.nodes.iter().find(|n| &n.id == peer_id) {
                    if let Some(src) = &peer.source {
                        let refs = self.graph_mention_evidence_for_edge(edge, &node, peer, &epochs);
                        if refs.is_empty() {
                            selected
                                .entry(src.idempotency_key())
                                .or_insert_with(|| (src.clone(), vec![]));
                        } else {
                            for r in refs {
                                select_reference(&mut selected, &r);
                            }
                        }
                    } else if peer.kind == NodeKind::Event {
                        for r in self.graph_mention_evidence_for_edge(edge, &node, peer, &epochs) {
                            select_reference(&mut selected, &r);
                        }
                    }
                }
            }
        }
        let GraphSources {
            sources,
            frames,
            handles,
            truncated,
        } = self.read_graph_sources(&read, &epochs, Some(&node), selected)?;
        let fact_view = fact.as_ref().map(|r| GraphFactDetail {
            state: fact_state(r).into(),
            predicate: r.claim.body.predicate.clone(),
            fields: r.claim.body.fields.clone(),
            confirmed_fields: r
                .claim
                .field_states
                .iter()
                .filter(|(_, s)| s.confirmed_by_user)
                .map(|(k, _)| k.clone())
                .collect(),
            recorded_at: r.claim.known_from.utc.to_rfc3339(),
            effective_time: match &r.claim.body.valid {
                BusinessValidity::Unknown { .. } => "生效时间未知".into(),
                BusinessValidity::Known { from, until } => format!(
                    "{}{}",
                    from.utc.to_rfc3339(),
                    until
                        .as_ref()
                        .map_or(String::new(), |t| format!(" — {}", t.utc.to_rfc3339()))
                ),
            },
        });
        if fact_view
            .as_ref()
            .is_some_and(|f| serde_json::to_vec(&f.fields).map_or(true, |v| v.len() > 65536))
        {
            return Err(error(
                "graph_fact_too_large",
                "这条记忆内容较多，请先按来源核对。",
            ));
        }
        observe(&node);
        let (latest, now_epochs) = self.graph_selection(&read, id)?;
        if latest != node || now_epochs != epochs || !self.graph_sources_current(&frames) {
            return Err(fail());
        }
        if let Some(fact) = &fact {
            self.modules
                .memory
                .read_selected_fact(
                    &fact.claim.revision,
                    &fact.head_revision,
                    &UseScope::LongTerm,
                    false,
                )
                .map_err(|_| fail())?;
        }
        let version = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(&node, &fact_view, &frames, &epochs)).map_err(|_| fail())?
            )
        );
        self.remember_graph_media(&epochs, handles)?;
        Ok(DesktopView::GraphNodeDetail {
            detail: Box::new(GraphNodeDetail {
                node,
                version,
                fact: fact_view,
                sources,
                sources_truncated: truncated,
            }),
        })
    }

    fn read_kb_graph_node(
        &self,
        read: &GraphRead,
        graph: &GraphSlice,
        id: &str,
    ) -> Result<DesktopView, UiError> {
        let Some(sn) = self.kb.get_node(id).ok().flatten().filter(|n| !n.deleted) else {
            return Err(fail());
        };
        let mut selected = SourceSelection::new();
        let ev_set: BTreeSet<&str> = sn.evidence_ids.iter().map(String::as_str).collect();
        if let Ok(entries) = self.kb.list_timeline_entries(false) {
            for e in entries {
                if e.project_id.as_deref() == Some(id) || ev_set.contains(e.id.to_string().as_str()) {
                    for sr in e.all_source_refs() {
                        selected
                            .entry(sr.idempotency_key())
                            .or_insert_with(|| (sr, vec![]));
                    }
                }
            }
        }
        if let Ok(edges) = self.kb.list_edges(false) {
            for edge in edges {
                let peer = if edge.from_id == id {
                    &edge.to_id
                } else if edge.to_id == id {
                    &edge.from_id
                } else {
                    continue;
                };
                if let Some(sr) = graph
                    .nodes
                    .iter()
                    .find(|n| n.id == *peer)
                    .and_then(|n| n.source.as_ref())
                {
                    selected
                        .entry(sr.idempotency_key())
                        .or_insert_with(|| (sr.clone(), vec![]));
                }
            }
        }
        let kind = match sn.kind.as_str() {
            "project" => NodeKind::Project,
            "person" => NodeKind::Person,
            "fact" => NodeKind::Fact,
            _ => NodeKind::Source,
        };
        let node = GraphNode {
            id: sn.id.clone(),
            kind,
            label: sn.title.clone(),
            entity: None,
            source: None,
            revision: None,
            time_label: None,
            availability: if sn.verified { "available" } else { "unconfirmed" }.into(),
        };
        let GraphSources {
            sources,
            frames,
            handles,
            truncated,
        } = self.read_graph_sources(read, &graph.epochs, Some(&node), selected)?;
        if !self.graph_sources_current(&frames) {
            return Err(fail());
        }
        let version = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(&node, &frames, &graph.epochs)).map_err(|_| fail())?
            )
        );
        self.remember_graph_media(&graph.epochs, handles)?;
        Ok(DesktopView::GraphNodeDetail {
            detail: Box::new(GraphNodeDetail {
                node,
                version,
                fact: None,
                sources,
                sources_truncated: truncated,
            }),
        })
    }

    fn read_graph_sources(
        &self,
        read: &GraphRead,
        epochs: &Epochs,
        node: Option<&GraphNode>,
        selected: SourceSelection,
    ) -> Result<GraphSources, UiError> {
        let mut sources = vec![];
        let mut frames = vec![];
        let mut pending = vec![];
        let mut budget = 48usize << 10;
        let mut sources_truncated = selected.len() > 8;
        for (source, references) in selected.into_values().take(8) {
            let record = self
                .modules
                .sources
                .current(&source, &UseScope::LongTerm)
                .map_err(|_| fail())?;
            if let Some(node) = node
                && node.source.as_ref() == Some(&source)
                && node.revision.as_ref() != Some(&record.revision)
            {
                return Err(fail());
            }
            let view = self.modules.sources.view(&source, &UseScope::LongTerm).ok();
            let (raw_asr_text, hotword_replacements) =
                crate::hotword_corrector::extract_hotword_provenance(view.as_ref());
            let current_reference = references.is_empty()
                || references
                    .iter()
                    .any(|r| r.source_revision == record.revision);
            let mut units = vec![];
            let mut truncated = false;
            if references.is_empty() {
                if let Some(view) = &view {
                    if view.revision != record.revision {
                        return Err(fail());
                    }
                    for unit in &view.units {
                        if units.len() >= 64 || budget < 4 {
                            truncated = true;
                            break;
                        }
                        let text = unit
                            .text
                            .chars()
                            .take(8192.min(budget / 4))
                            .collect::<String>();
                        truncated |= text.len() != unit.text.len();
                        budget = budget.saturating_sub(text.len());
                        let (start_ms, end_ms) = bounds(unit.audio_range.as_ref());
                        units.push(DetailUnit {
                            id: stable_id(&(&source, &unit.unit)),
                            label: unit_label(&unit.unit),
                            text,
                            start_ms,
                            end_ms,
                            speaker: None,
                            identity_status: None,
                            speaker_review_key: None,
                            unit_index: None,
                            speaker_label: None,
                            speaker_cluster_id: None,
                            speaker_claimed: None,
                            track_role: None,
                        });
                    }
                }
            } else {
                for reference in references {
                    if units.len() >= 64 || budget < 4 {
                        truncated = true;
                        break;
                    }
                    let resolved = self
                        .modules
                        .sources
                        .resolve(&reference, &UseScope::LongTerm)
                        .map_err(|_| fail())?;
                    if resolved.current_revision != record.revision {
                        return Err(fail());
                    }
                    let (label, audio) = match &reference.locator {
                        EvidenceLocator::Text { unit, .. } => (
                            format!("引用原话 · {}", unit_label(unit)),
                            view.as_ref()
                                .filter(|v| v.revision == reference.source_revision)
                                .and_then(|v| v.units.iter().find(|u| u.unit == *unit))
                                .and_then(|u| u.audio_range.as_ref()),
                        ),
                        other => ("来源定位".into(), Some(other)),
                    };
                    let raw = resolved.exact_text.unwrap_or_default();
                    let text = raw.chars().take(8192.min(budget / 4)).collect::<String>();
                    truncated |= text.len() != raw.len();
                    budget = budget.saturating_sub(text.len());
                    let (start_ms, end_ms) = bounds(audio);
                    units.push(DetailUnit {
                        id: stable_id(&reference),
                        label,
                        text,
                        start_ms,
                        end_ms,
                        speaker: None,
                        identity_status: None,
                        speaker_review_key: None,
                        unit_index: None,
                        speaker_label: None,
                        speaker_cluster_id: None,
                        speaker_claimed: None,
                        track_role: None,
                    });
                }
            }
            let av = BTreeMap::from([
                ("raw".into(), availability(&record.availability.raw)),
                ("excerpt".into(), availability(&record.availability.excerpt)),
                (
                    "transcript".into(),
                    availability(&record.availability.transcript),
                ),
                ("image".into(), availability(&record.availability.image)),
            ]);
            let mime = EventDetailService::media_mime(&record);
            let playable = current_reference
                && mime.is_some_and(|m| {
                    record.content_bytes <= crate::event_details::media_handle_max_bytes(m)
                })
                && record.availability.raw == Availability::Available
                && (!matches!(record.kind, SourceKind::Screen | SourceKind::ImportedImage)
                    || record.availability.image == Availability::Available);
            let handle = if playable && let Some(mime) = mime {
                let token = RunId::new();
                pending.push((
                    token,
                    GraphMedia {
                        read: read.clone(),
                        source: source.clone(),
                        revision: record.revision.clone(),
                        epochs: epochs.clone(),
                        mime: mime.into(),
                        expires_ms: now().utc.timestamp_millis() + 120000,
                    },
                ));
                Some(token)
            } else {
                None
            };
            let source_id = stable_id(&(
                &read.target,
                &record.source,
                &record.revision,
                &record.availability,
                &epochs,
            ));
            sources.push(DetailSource {
                id: source_id,
                label: record.display_name.clone(),
                source_kind: serde_json::to_value(&record.kind)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                source_revision: record.revision.revision_id.to_string(),
                original_time: source_original_time(
                    &self.modules.sources,
                    &record.source,
                    &record.time.occurred,
                ),
                availability: av,
                units,
                truncated,
                media_handle: handle,
                media_kind: handle.map(|_| {
                    if mime.is_some_and(|s| s.starts_with("image/")) {
                        "image"
                    } else {
                        "audio"
                    }
                    .into()
                }),
                raw_asr_text,
                hotword_replacements,
                source_key: Some(source.idempotency_key()),
                track_role: None,
                meeting_app: None,
            });
            frames.push((record.source, record.revision, record.availability));
            sources_truncated |= truncated;
        }
        Ok(GraphSources {
            sources,
            frames,
            handles: pending,
            truncated: sources_truncated,
        })
    }

    fn graph_sources_current(
        &self,
        frames: &[(SourceRef, RevisionRef, SourceAvailability)],
    ) -> bool {
        frames.iter().all(|(source, revision, availability)| {
            self.modules
                .sources
                .current(source, &UseScope::LongTerm)
                .is_ok_and(|r| r.revision == *revision && r.availability == *availability)
        })
    }

    fn remember_graph_media(
        &self,
        epochs: &Epochs,
        new_handles: Vec<(RunId, GraphMedia)>,
    ) -> Result<(), UiError> {
        let mut handles = self.graph_media.lock().map_err(|_| fail())?;
        handles.retain(|_, h| h.expires_ms > now().utc.timestamp_millis() && &h.epochs == epochs);
        while handles.len() + new_handles.len() > 64 {
            let Some(key) = handles.keys().next().copied() else {
                break;
            };
            handles.remove(&key);
        }
        handles.extend(new_handles);
        Ok(())
    }

    pub(super) fn read_graph_edge(
        &self,
        event: Option<EntityId>,
        after: Option<EntityId>,
        focus: Option<&GraphFocus>,
        edge: &EvidenceEdge,
    ) -> Result<DesktopView, UiError> {
        let read = GraphRead {
            event,
            after,
            focus: focus.cloned(),
            target: GraphTarget::Edge(edge.clone()),
        };
        let (from, to, epochs) = self.selected_edge(&read, edge)?;
        let proof = self.graph_relation_evidence(edge, &from, &to, &epochs)?;
        let mut selected = SourceSelection::new();
        for reference in &proof.references {
            select_reference(&mut selected, reference);
        }
        let GraphSources {
            sources,
            frames,
            handles,
            truncated,
        } = self.read_graph_sources(&read, &epochs, None, selected)?;
        let (latest_from, latest_to, latest_epochs) = self.selected_edge(&read, edge)?;
        if latest_epochs != epochs
            || latest_from != from
            || latest_to != to
            || self.graph_relation_evidence(edge, &latest_from, &latest_to, &latest_epochs)?
                != proof
            || !self.graph_sources_current(&frames)
        {
            return Err(fail());
        }
        self.remember_graph_media(&epochs, handles)?;
        Ok(DesktopView::GraphEdgeDetail {
            detail: Box::new(GraphEdgeDetail {
                edge: edge.clone(),
                from_label: from.label,
                to_label: to.label,
                origin: proof.origin,
                sources,
                sources_truncated: truncated,
            }),
        })
    }

    fn graph_media_selection(&self, binding: &GraphMedia) -> Result<RunId, UiError> {
        let matches =
            |r: &EvidenceRef| r.source == binding.source && r.source_revision == binding.revision;
        match &binding.read.target {
            GraphTarget::Node(id) => {
                let (node, epochs) = self.graph_selection(&binding.read, id)?;
                if epochs != binding.epochs
                    || !(node.source.as_ref() == Some(&binding.source)
                        || self
                            .graph_fact(&node)?
                            .is_some_and(|fact| fact.claim.body.evidence.iter().any(matches)))
                {
                    return Err(fail());
                }
                Ok(stable_id(&node))
            }
            GraphTarget::Edge(edge) => {
                let (from, to, epochs) = self.selected_edge(&binding.read, edge)?;
                if epochs != binding.epochs {
                    return Err(fail());
                }
                let proof = self.graph_relation_evidence(edge, &from, &to, &epochs)?;
                if !proof.references.iter().any(matches) {
                    return Err(fail());
                }
                Ok(stable_id(&(from, to, proof.origin, proof.references)))
            }
        }
    }

    pub(super) fn read_graph_media(&self, handle: RunId) -> Result<DesktopView, UiError> {
        let binding = self
            .graph_media
            .lock()
            .map_err(|_| fail())?
            .get(&handle)
            .cloned()
            .ok_or_else(fail)?;
        if now().utc.timestamp_millis() >= binding.expires_ms {
            return Err(fail());
        }
        let selection = self.graph_media_selection(&binding)?;
        let record = self
            .modules
            .sources
            .current(&binding.source, &UseScope::LongTerm)
            .map_err(|_| fail())?;
        if record.revision != binding.revision
            || record.content_bytes > 4 << 20
            || record.availability.raw != Availability::Available
            || EventDetailService::media_mime(&record) != Some(binding.mime.as_str())
            || matches!(record.kind, SourceKind::Screen | SourceKind::ImportedImage)
                && record.availability.image != Availability::Available
        {
            return Err(fail());
        }
        let bytes = Zeroizing::new(
            if binding.mime.starts_with("image/") {
                self.modules
                    .sources
                    .display_image_bytes(&binding.source, &UseScope::LongTerm)
            } else {
                self.modules
                    .sources
                    .display_raw_bytes(&binding.source, &UseScope::LongTerm)
            }
            .map_err(|_| fail())?,
        );
        if self.graph_media_selection(&binding)? != selection
            || !self
                .modules
                .sources
                .current(&binding.source, &UseScope::LongTerm)
                .is_ok_and(|v| {
                    v.revision == record.revision && v.availability == record.availability
                })
            || now().utc.timestamp_millis() >= binding.expires_ms
        {
            return Err(fail());
        }
        Ok(DesktopView::SourceMedia {
            handle,
            mime_type: binding.mime,
            base64: STANDARD.encode(bytes.as_slice()),
            source_revision: binding.revision.revision_id.to_string(),
        })
    }

    pub(super) fn read_graph_media_chunk(
        &self,
        handle_str: &str,
        offset_bytes: u64,
        max_bytes: Option<u32>,
    ) -> Result<DesktopView, UiError> {
        let handle = uuid::Uuid::parse_str(handle_str.trim())
            .ok()
            .and_then(|u| RunId::try_from(u).ok())
            .ok_or_else(fail)?;
        let binding = self
            .graph_media
            .lock()
            .map_err(|_| fail())?
            .get(&handle)
            .cloned()
            .ok_or_else(fail)?;
        if now().utc.timestamp_millis() >= binding.expires_ms {
            return Err(fail());
        }
        let max_size = crate::event_details::media_handle_max_bytes(&binding.mime);
        let selection = self.graph_media_selection(&binding)?;
        let record = self
            .modules
            .sources
            .current(&binding.source, &UseScope::LongTerm)
            .map_err(|_| fail())?;
        if record.revision != binding.revision
            || record.content_bytes > max_size
            || record.availability.raw != Availability::Available
            || EventDetailService::media_mime(&record) != Some(binding.mime.as_str())
            || matches!(record.kind, SourceKind::Screen | SourceKind::ImportedImage)
                && record.availability.image != Availability::Available
        {
            return Err(fail());
        }
        let bytes = Zeroizing::new(
            if binding.mime.starts_with("image/") {
                self.modules
                    .sources
                    .display_image_bytes(&binding.source, &UseScope::LongTerm)
            } else {
                self.modules
                    .sources
                    .display_raw_bytes(&binding.source, &UseScope::LongTerm)
            }
            .map_err(|_| fail())?,
        );
        if bytes.len() as u64 > max_size
            || self.graph_media_selection(&binding)? != selection
            || !self
                .modules
                .sources
                .current(&binding.source, &UseScope::LongTerm)
                .is_ok_and(|v| {
                    v.revision == record.revision && v.availability == record.availability
                })
            || now().utc.timestamp_millis() >= binding.expires_ms
        {
            return Err(fail());
        }
        crate::event_details::build_media_chunk_view(
            handle,
            &binding.revision.revision_id.to_string(),
            binding.mime,
            bytes.as_slice(),
            offset_bytes,
            max_bytes,
        )
    }
}
#[cfg(test)]
#[path = "desktop_graph_reader_tests.rs"]
mod tests;
