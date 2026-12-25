//! Rebuild source-backed MEM links through owner ports; never infer a person,
//! project adoption or business completion from an imported mention.
use super::*;
use memoweave_memory::{FactView, ProposalKind};
use memoweave_memory_graph::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn fact_id(fact: &FactView) -> String {
    format!(
        "fact:{}:{}",
        fact.claim.revision.entity_id, fact.claim.revision.revision_id
    )
}
pub(crate) fn fact_state(fact: &FactView) -> &'static str {
    if fact.claim.change == ProposalKind::Conflict {
        "conflict"
    } else if fact.claim.body.confirmed_by_user {
        "user_confirmed"
    } else {
        "unconfirmed"
    }
}
fn predicate_display_prefix(predicate: &str) -> Option<&'static str> {
    match predicate.trim().to_ascii_lowercase().as_str() {
        "budget" => Some("预算"),
        "metric" | "kpi_target" => Some("指标"),
        "policy_rule" => Some("规则"),
        "decision" => Some("决议"),
        "schedule" => Some("排期"),
        "risk" => Some("风险"),
        "dependency" => Some("依赖"),
        "constraint" => Some("约定"),
        _ => None,
    }
}

fn field_str(fields: &BTreeMap<String, serde_json::Value>, key: &str) -> Option<String> {
    fields.get(key).and_then(|v| {
        let s = v
            .as_str()
            .map(str::trim)
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string());
        (!s.is_empty()).then_some(s)
    })
}

fn fact_label(fact: &FactView) -> String {
    let fields = &fact.claim.body.fields;
    let raw = if fact.claim.body.predicate.starts_with("mention.") {
        format!(
            "提及{}",
            fields
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("待核对对象")
        )
    } else if let (Some(lbl), Some(val)) = (
        field_str(fields, "label").or_else(|| field_str(fields, "attribute")),
        field_str(fields, "value")
            .or_else(|| field_str(fields, "target"))
            .or_else(|| field_str(fields, "threshold"))
            .or_else(|| field_str(fields, "terms")),
    ) {
        let unit = field_str(fields, "unit")
            .or_else(|| field_str(fields, "currency"))
            .unwrap_or_default();
        format!("{lbl}：{val}{unit}")
    } else if fact.claim.body.predicate == "budget" {
        format!(
            "预算：{}{}",
            ["budget", "amount", "cost"]
                .iter()
                .find_map(|k| field_str(fields, k))
                .unwrap_or_else(|| "待核对".into()),
            field_str(fields, "currency").unwrap_or_default()
        )
    } else {
        let vals = fields
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "project_name" | "unit" | "currency"))
            .take(2)
            .map(|(_, v)| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            })
            .collect::<Vec<_>>()
            .join("；");
        let unit = field_str(fields, "unit")
            .or_else(|| field_str(fields, "currency"))
            .unwrap_or_default();
        match predicate_display_prefix(&fact.claim.body.predicate) {
            Some(prefix) if !vals.is_empty() => format!("{prefix}：{vals}{unit}"),
            _ => format!("{vals}{unit}"),
        }
    };
    format!(
        "{} · {}",
        match fact_state(fact) {
            "user_confirmed" => "已核对",
            "conflict" => "冲突候选",
            _ => "待核对",
        },
        raw
    )
    .chars()
    .take(256)
    .collect()
}
pub(super) fn fact_node(fact: &FactView) -> GraphNode {
    let revision = &fact.claim.revision;
    GraphNode {
        id: fact_id(fact),
        kind: NodeKind::Fact,
        label: fact_label(fact),
        entity: Some(revision.entity_id),
        source: None,
        revision: Some(revision.clone()),
        time_label: Some(if matches!(fact.claim.body.valid, memoweave_memory::BusinessValidity::Unknown { .. }) {
            "生效时间未知".into()
        } else {
            "生效时间见记忆依据".into()
        }),
        availability: fact_state(fact).into(),
    }
}

impl DesktopRoot {
    pub(super) fn expand_memory_graph(
        &self,
        mut base: GraphSlice,
    ) -> Result<GraphSlice, memoweave_desktop::UiError> {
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
        if current().as_ref() != Some(&base.epochs) {
            return Err(unavailable());
        }
        let visual_by_source = self.source_visual_availability();
        let mut nodes = BTreeMap::new();
        let mut sources = vec![];
        let mut source_frames = vec![];
        for mut node in base.nodes {
            if let Some(reference) = &node.source {
                let Ok(record) = self.modules.sources.current(reference, &UseScope::LongTerm)
                else {
                    continue;
                };
                if node.revision.as_ref() != Some(&record.revision) {
                    return Err(unavailable());
                }
                let vis = visual_by_source
                    .get(&reference.idempotency_key())
                    .copied();
                node.availability = super::graph::resolve_source_availability(
                    record.availability.raw == Availability::Available,
                    vis,
                )
                .into();
                sources.push(record.source.clone());
                source_frames.push((record.source, record.revision, record.availability));
            }
            nodes.insert(node.id.clone(), node);
        }
        let mut edges = base
            .edges
            .into_iter()
            .filter(|e| nodes.contains_key(&e.from) && nodes.contains_key(&e.to))
            .collect::<Vec<_>>();
        if sources.is_empty() {
            if current().as_ref() != Some(&base.epochs) {
                return Err(unavailable());
            }
            base.nodes = nodes.into_values().collect();
            base.edges = edges;
            return Ok(base);
        }
        let page = crate::graph_paths::facts_for_sources(
            &self.modules.memory, &sources, &now(), 64, |_| true,
        )
            .map_err(|_| unavailable())?;
        let mut partial = base.truncated || page.truncated;
        let mut fact_frames = vec![];
        for fact in page.items {
            if nodes.len() >= 300 {
                partial = true;
                break;
            }
            let key = fact_id(&fact);
            let status = fact_state(&fact);
            let revision = &fact.claim.revision;
            nodes.insert(key.clone(), fact_node(&fact));
            let relation = if status == "user_confirmed" {
                Relation::ConfirmedFact
            } else {
                Relation::CandidateFact
            };
            let mut parents = BTreeSet::new();
            for evidence in &fact.claim.body.evidence {
                let source_key = format!("source:{}", evidence.source.idempotency_key());
                if nodes.contains_key(&source_key) {
                    if parents.insert(source_key.clone()) {
                        edges.push(EvidenceEdge {
                            from: source_key.clone(),
                            to: key.clone(),
                            relation,
                            evidence_key: revision.revision_id.to_string(),
                            status: status.into(),
                        });
                    }
                    // This means supported by an imported/observed source,
                    // never that the import action performed the claimed work.
                    for edge in &base_links(&edges, &source_key) {
                        if parents.insert(edge.clone()) {
                            edges.push(EvidenceEdge {
                                from: edge.clone(),
                                to: key.clone(),
                                relation,
                                evidence_key: revision.revision_id.to_string(),
                                status: "source_supported".into(),
                            });
                        }
                    }
                }
            }
            if fact.claim.body.predicate == "mention.project"
                && fact.claim.body.project.is_none()
                && let Some(pname) = fact
                    .claim
                    .body
                    .fields
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let resolved = self
                    .modules
                    .memory
                    .find_entities(pname, None)
                    .ok()
                    .and_then(|list| {
                        list.into_iter().find(|entry| {
                            entry.entity.kind == memoweave_memory::EntityKind::Project
                                && entry.entity.redirected_to.is_none()
                                && entry.entity.name == pname
                        })
                    });
                let (proj_key, proj_entity, proj_rev) = if let Some(entry) = resolved {
                    (
                        format!("entity:{}", entry.entity.id),
                        Some(entry.entity.id),
                        Some(entry.revision),
                    )
                } else {
                    (
                        format!("project-mention:{}", crate::event_details::stable_id(&pname)),
                        None,
                        None,
                    )
                };
                if nodes.contains_key(&proj_key) || nodes.len() < 300 {
                    nodes.entry(proj_key.clone()).or_insert_with(|| GraphNode {
                        id: proj_key.clone(),
                        kind: NodeKind::Project,
                        label: pname.chars().take(256).collect(),
                        entity: proj_entity,
                        source: None,
                        revision: proj_rev,
                        time_label: None,
                        availability: if proj_entity.is_some() { "available" } else { "unconfirmed" }.into(),
                    });
                    edges.push(EvidenceEdge {
                        from: key.clone(),
                        to: proj_key.clone(),
                        relation: Relation::Project,
                        evidence_key: revision.revision_id.to_string(),
                        status: "candidate_scope".into(),
                    });
                    for parent in &parents {
                        edges.push(EvidenceEdge {
                            from: parent.clone(),
                            to: proj_key.clone(),
                            relation: Relation::Project,
                            evidence_key: revision.revision_id.to_string(),
                            status: "candidate_scope".into(),
                        });
                    }
                }
            }
            for (entity, relation) in [
                (fact.claim.body.project, Relation::Project),
                (fact.claim.body.subject, Relation::Subject),
            ] {
                let Some(entity) = entity else {
                    continue;
                };
                let Ok(entry) = self.modules.memory.resolve_entity(entity) else {
                    continue;
                };
                let kind = match entry.entity.kind {
                    memoweave_memory::EntityKind::Project => NodeKind::Project,
                    memoweave_memory::EntityKind::Person => NodeKind::Person,
                    _ => continue,
                };
                let entity_key = format!("entity:{}", entry.entity.id);
                if !nodes.contains_key(&entity_key) && nodes.len() >= 300 {
                    partial = true;
                    continue;
                }
                nodes.insert(
                    entity_key.clone(),
                    GraphNode {
                        id: entity_key.clone(),
                        kind,
                        label: entry.entity.name.chars().take(256).collect(),
                        entity: Some(entry.entity.id),
                        source: None,
                        revision: Some(entry.revision),
                        time_label: None,
                        availability: "available".into(),
                    },
                );
                edges.push(EvidenceEdge {
                    from: key.clone(),
                    to: entity_key,
                    relation,
                    evidence_key: revision.revision_id.to_string(),
                    status: if status == "user_confirmed" {
                        "user_confirmed"
                    } else {
                        "candidate_scope"
                    }
                    .into(),
                });
            }
            fact_frames.push((fact.claim.revision, fact.head_revision));
        }
        partial |= self.add_people_relations(&mut nodes, &mut edges, &stamp.epochs);
        if source_frames.iter().any(|(s, r, a)| {
            !self
                .modules
                .sources
                .current(s, &UseScope::LongTerm)
                .is_ok_and(|x| x.revision == *r && x.availability == *a)
        }) || fact_frames.iter().any(|(r, h)| {
            self.modules
                .memory
                .read_selected_fact(r, h, &UseScope::LongTerm, false)
                .is_err()
        }) {
            return Err(unavailable());
        }
        let status_rank = |s: &str| -> u8 {
            match s {
                "user_confirmed" => 5,
                "owner_verified" => 4,
                "native_import_receipt" => 3,
                "observed" | "source_supported" => 2,
                _ => 1,
            }
        };
        let mut deduped: BTreeMap<(String, String, Relation), EvidenceEdge> = BTreeMap::new();
        for edge in edges {
            let key = (edge.from.clone(), edge.to.clone(), edge.relation);
            deduped
                .entry(key)
                .and_modify(|existing| {
                    if status_rank(&edge.status) > status_rank(&existing.status) {
                        *existing = edge.clone();
                    }
                })
                .or_insert(edge);
        }
        let edges: Vec<EvidenceEdge> = deduped.into_values().collect();
        let mut graph = project(
            stamp.epochs,
            nodes.into_values().collect(),
            edges,
            base.center.as_deref(),
            100,
            |_| true,
            current,
        )
        .map_err(|_| unavailable())?;
        graph.next = base.next;
        graph.truncated |= partial;
        graph.gaps.extend(base.gaps);
        if page.truncated {
            graph.gaps.push(GraphGap::QueryBudget);
        }
        graph.gaps.sort_unstable();
        graph.gaps.dedup();
        Ok(graph)
    }
}
fn base_links(edges: &[EvidenceEdge], source: &str) -> Vec<String> {
    edges
        .iter()
        .filter(|e| {
            e.to == source && (e.from.starts_with("event:") || e.from.starts_with("observation:"))
        })
        .map(|e| e.from.clone())
        .collect()
}
