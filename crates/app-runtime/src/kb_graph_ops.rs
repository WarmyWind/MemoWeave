//! Knowledge Graph CRUD, Merge, and Enriched Query orchestration on DesktopRoot.
use crate::{
    desktop_root::{
        DesktopRoot,
        kb_curation::{
            detect_duplicate_groups, nodes_explicitly_disambiguated, normalize_canonical_title,
            parse_person_tokens,
        },
        people::{canonical_person_core_lower, parse_entity_node_id},
    },
    kb_store::{KbStore, StoredKbEdge, StoredKbNode, StoredNodeOverride, now_ms},
};
use memoweave_desktop::*;
use memoweave_domain::{EntityId, RunId};
use memoweave_memory::EntityKind;
use memoweave_memory_graph::{NodeKind, Relation};
use memoweave_policy::Stage;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

fn kind_to_str(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Event => "event",
        NodeKind::Observation => "observation",
        NodeKind::Person => "person",
        NodeKind::Project => "project",
        NodeKind::Fact => "fact",
        NodeKind::Task => "task",
        NodeKind::Document => "document",
        NodeKind::Audio => "audio",
        NodeKind::Transcript => "transcript",
        NodeKind::Image => "image",
        NodeKind::Source => "source",
    }
}

pub(crate) fn relation_to_label(rel: &str) -> String {
    match rel {
        "participant" => "参与".into(),
        "project" => "属于项目".into(),
        "task" => "任务关联".into(),
        "subject" => "主题".into(),
        "evidence" => "来源依据".into(),
        "observed_in" => "观察来源".into(),
        "confirmed_fact" => "已核对事实".into(),
        "candidate_fact" => "候选事实".into(),
        "speaker" => "发言人".into(),
        "mentioned_in" => "提及".into(),
        "assigned_by" => "交办".into(),
        "assigned_to" | "owner" => "负责".into(),
        "depends_on" | "dependency" => "依赖".into(),
        "decision" | "decides" => "决策".into(),
        "co_participant" => "共同参与".into(),
        "related_work" => "关联工作".into(),
        "related_to" => "主题相关".into(),
        "part_of" => "隶属于".into(),
        "belongs_to" => "归属项目".into(),
        "meeting_of" => "项目会议".into(),
        "reference_for" => "参考资料".into(),
        "archived_under" => "归档于".into(),
        other if !other.is_empty() => other.to_owned(),
        _ => "关联".into(),
    }
}

fn rel_enum_str(rel: Relation) -> &'static str {
    match rel {
        Relation::Evidence => "evidence",
        Relation::ObservedIn => "observed_in",
        Relation::Participant => "participant",
        Relation::Subject => "subject",
        Relation::Project => "project",
        Relation::Task => "task",
        Relation::VersionCandidate => "version_candidate",
        Relation::ConfirmedFact => "confirmed_fact",
        Relation::CandidateFact => "candidate_fact",
        Relation::HistoricalFact => "historical_fact",
        Relation::Speaker => "speaker",
        Relation::MentionedIn => "mentioned_in",
        Relation::AssignedBy => "assigned_by",
        Relation::AssignedTo => "assigned_to",
        Relation::CoParticipant => "co_participant",
        Relation::RelatedWork => "related_work",
        Relation::WorkRequirement => "work_requirement",
        Relation::WorkAction => "work_action",
        Relation::WorkProduct => "work_product",
        Relation::WorkFeedback => "work_feedback",
        Relation::WorkChange => "work_change",
    }
}

pub(crate) fn valid_kb_node_kind(kind: &str) -> bool {
    matches!(
        kind,
        "project"
            | "person"
            | "topic"
            | "decision"
            | "note"
            | "event"
            | "document"
            | "task"
            | "fact"
    )
}

fn merge_unique(dst: &mut Vec<String>, extra: impl IntoIterator<Item = String>) {
    for item in extra {
        let clean = item.trim().to_owned();
        if !clean.is_empty() && !dst.iter().any(|x| x.eq_ignore_ascii_case(&clean)) {
            dst.push(clean);
        }
    }
}

fn canonical_survivor_rank(node: &KbGraphNode) -> (u8, u8, u8, u8, u32, usize) {
    let family_rank: u8 = match node.kind.as_str() {
        "document" => {
            if node.id.starts_with("source:") || node.source.is_some() {
                6
            } else if node.origin == "manual" {
                5
            } else if node.id.starts_with("kb-folder-doc:") {
                4
            } else {
                3
            }
        }
        "person" => {
            if node.id.starts_with("entity:") || node.entity.is_some() {
                6
            } else if node.origin == "manual" && node.verified {
                5
            } else if node.verified {
                4
            } else if node.id.starts_with("person-mention:") {
                2
            } else {
                3
            }
        }
        _ => {
            // project / topic
            if node.id.starts_with("entity:") || node.entity.is_some() {
                6
            } else if node.origin == "manual" {
                5
            } else if node.id.starts_with("kb-folder-") {
                4
            } else if node.id.starts_with("kb-project:") || node.id.starts_with("kb-topic:") {
                3
            } else if node.id.starts_with("project-mention:") {
                1
            } else {
                2
            }
        }
    };
    (
        family_rank,
        u8::from(node.verified),
        u8::from(node.source.is_some() || node.entity.is_some()),
        u8::from(!node.summary.trim().is_empty()),
        node.evidence_count,
        node.tags.len() + node.aliases.len(),
    )
}

fn should_auto_coalesce_pair(a: &KbGraphNode, b: &KbGraphNode) -> bool {
    if a.id == b.id || a.kind != b.kind || a.archived != b.archived {
        return false;
    }
    if nodes_explicitly_disambiguated(a, b) {
        return false;
    }
    // Keep explicitly manually created duplicate nodes distinguishable so intentional
    // manual-merge / duplicate_groups_count / KbReorganizeSelection workflows work unchanged.
    if a.origin == "manual" && b.origin == "manual" {
        return false;
    }
    if a.kind == "document" {
        if a.id.starts_with("kb-folder-doc:") && b.id.starts_with("kb-folder-doc:") {
            if a.project_id.is_some() && b.project_id.is_some() && a.project_id != b.project_id {
                return false;
            }
            if !a.aliases.is_empty()
                && !b.aliases.is_empty()
                && a.aliases
                    .iter()
                    .all(|x| !b.aliases.iter().any(|y| y.eq_ignore_ascii_case(x)))
            {
                return false;
            }
        }
        if a.id.starts_with("source:")
            && b.id.starts_with("source:")
            && a.source.is_some()
            && b.source.is_some()
            && a.source != b.source
        {
            return false;
        }
    }
    true
}

fn normalize_path_slashes(raw: &str) -> String {
    raw.trim().replace('\\', "/").to_ascii_lowercase()
}

fn absorb_node_into_survivor(survivor: &mut KbGraphNode, absorbed: KbGraphNode) {
    if !absorbed.label.trim().is_empty()
        && !absorbed
            .label
            .trim()
            .eq_ignore_ascii_case(survivor.label.trim())
    {
        merge_unique(&mut survivor.aliases, [absorbed.label]);
    }
    merge_unique(&mut survivor.aliases, absorbed.aliases);
    let canon_lower = survivor.label.trim().to_lowercase();
    survivor
        .aliases
        .retain(|a| !a.trim().is_empty() && a.trim().to_lowercase() != canon_lower);
    merge_unique(&mut survivor.tags, absorbed.tags);
    if survivor.summary.trim().is_empty() && !absorbed.summary.trim().is_empty() {
        survivor.summary = absorbed.summary;
    }
    if survivor.project_id.is_none() && absorbed.project_id.is_some() {
        survivor.project_id = absorbed.project_id;
    }
    if survivor.role.is_none() && absorbed.role.is_some() {
        survivor.role = absorbed.role;
    }
    if survivor.identity.is_none() && absorbed.identity.is_some() {
        survivor.identity = absorbed.identity;
    }
    if survivor.source.is_none() && absorbed.source.is_some() {
        survivor.source = absorbed.source;
    }
    if survivor.entity.is_none() && absorbed.entity.is_some() {
        survivor.entity = absorbed.entity;
    }
    if survivor.time_label.is_none() && absorbed.time_label.is_some() {
        survivor.time_label = absorbed.time_label;
    }
    survivor.verified |= absorbed.verified;
    if survivor.kind == "person" && (survivor.entity.is_some() || survivor.id.starts_with("entity:"))
    {
        survivor.verified = true;
        survivor.availability = "user_confirmed".into();
    } else if survivor.verified && survivor.availability == "unconfirmed" {
        survivor.availability = "available".into();
    }
    survivor.evidence_count = survivor.evidence_count.max(absorbed.evidence_count);
}

/// Deterministic canonical coalescing pass over projected graph nodes sharing identical
/// `(kind, archived, normalize_canonical_title(label))` across automatic/projected origins
/// (`kb-folder-proj:`, `kb-folder-doc:`, `source:`, `entity:`, `project-mention:`, `kb-project:`,
/// `kb-topic:`, etc.) — collapsing exact-title cross-origin duplicates into ONE canonical node
/// and remapping all `project_id` references and incident edges cleanly with zero self-loops.
fn coalesce_canonical_projected_nodes(
    nodes_map: &mut BTreeMap<String, KbGraphNode>,
    raw_edges: &mut Vec<KbGraphEdge>,
) {
    // 1. Group candidate nodes by `(kind, archived, normalize_canonical_title(label))`
    let mut buckets: BTreeMap<(String, bool, String), Vec<String>> = BTreeMap::new();
    for (id, node) in nodes_map.iter() {
        if !matches!(node.kind.as_str(), "project" | "document" | "person" | "topic") {
            continue;
        }
        let norm = normalize_canonical_title(&node.label);
        if norm.is_empty() {
            continue;
        }
        buckets
            .entry((node.kind.clone(), node.archived, norm))
            .or_default()
            .push(id.clone());
    }

    let mut coalesce_remap: BTreeMap<String, String> = BTreeMap::new();

    for ids in buckets.into_values() {
        if ids.len() < 2 {
            continue;
        }
        // Build maximal clique-safe clusters so two non-coalesceable nodes (e.g. two manual
        // duplicates) are NEVER transitively merged through a third automatic node.
        let mut clusters: Vec<Vec<String>> = Vec::new();
        for id in ids {
            let Some(cand) = nodes_map.get(&id) else {
                continue;
            };
            let mut placed = false;
            for cluster in &mut clusters {
                let all_ok = cluster.iter().all(|member_id| {
                    nodes_map
                        .get(member_id)
                        .is_some_and(|m| should_auto_coalesce_pair(cand, m))
                });
                if all_ok {
                    cluster.push(id.clone());
                    placed = true;
                    break;
                }
            }
            if !placed {
                clusters.push(vec![id]);
            }
        }
        for cluster in clusters {
            if cluster.len() < 2 {
                continue;
            }
            let keep_id = cluster
                .iter()
                .max_by(|a, b| {
                    let na = &nodes_map[*a];
                    let nb = &nodes_map[*b];
                    canonical_survivor_rank(na)
                        .cmp(&canonical_survivor_rank(nb))
                        .then_with(|| b.cmp(a))
                })
                .unwrap()
                .clone();
            for member_id in cluster {
                if member_id == keep_id {
                    continue;
                }
                if let Some(absorbed) = nodes_map.remove(&member_id)
                    && let Some(survivor) = nodes_map.get_mut(&keep_id)
                {
                    absorb_node_into_survivor(survivor, absorbed);
                    coalesce_remap.insert(member_id, keep_id.clone());
                }
            }
        }
    }

    // 2. Also fold any path-qualified `source:` document (`folder\sub\file.txt`) with a
    //    `kb-folder-doc:` card whose relative-path alias matches that path suffix.
    let folder_doc_ids: Vec<String> = nodes_map
        .keys()
        .filter(|id| id.starts_with("kb-folder-doc:"))
        .cloned()
        .collect();
    let source_doc_ids: Vec<String> = nodes_map
        .iter()
        .filter(|(id, n)| id.starts_with("source:") && n.kind == "document")
        .map(|(id, _)| id.clone())
        .collect();
    for fdoc_id in folder_doc_ids {
        let Some(fdoc) = nodes_map.get(&fdoc_id) else {
            continue;
        };
        if fdoc.kind != "document" {
            continue;
        }
        let fdoc_leaf = normalize_canonical_title(&fdoc.label);
        let fdoc_rel_paths: Vec<String> = fdoc
            .aliases
            .iter()
            .map(|a| normalize_path_slashes(a))
            .filter(|a| !a.is_empty())
            .collect();
        if fdoc_rel_paths.is_empty() {
            continue;
        }
        let matched_source_id = source_doc_ids.iter().find(|sid| {
            nodes_map.get(*sid).is_some_and(|snode| {
                if snode.archived != fdoc.archived || !should_auto_coalesce_pair(snode, fdoc) {
                    return false;
                }
                let spath = normalize_path_slashes(&snode.label);
                let sleaf = normalize_canonical_title(
                    snode.label.rsplit(['/', '\\']).next().unwrap_or(&snode.label),
                );
                sleaf == fdoc_leaf
                    && fdoc_rel_paths
                        .iter()
                        .any(|rel| spath == *rel || spath.ends_with(&format!("/{rel}")))
            })
        });
        if let Some(target_sid) = matched_source_id.cloned()
            && let Some(absorbed) = nodes_map.remove(&fdoc_id)
            && let Some(survivor) = nodes_map.get_mut(&target_sid)
        {
            absorb_node_into_survivor(survivor, absorbed);
            coalesce_remap.insert(fdoc_id, target_sid);
        }
    }

    if coalesce_remap.is_empty() {
        return;
    }

    let resolve_remapped = |id: &str| -> String {
        let mut cur = id;
        for _ in 0..4 {
            let Some(next) = coalesce_remap.get(cur) else {
                break;
            };
            if next == cur {
                break;
            }
            cur = next.as_str();
        }
        cur.to_owned()
    };

    for node in nodes_map.values_mut() {
        if let Some(ref pid) = node.project_id {
            let mapped = resolve_remapped(pid);
            if mapped != *pid {
                node.project_id = Some(mapped);
            }
        }
    }

    for edge in raw_edges.iter_mut() {
        if coalesce_remap.contains_key(&edge.from) {
            edge.from = resolve_remapped(&edge.from);
        }
        if coalesce_remap.contains_key(&edge.to) {
            edge.to = resolve_remapped(&edge.to);
        }
    }
    raw_edges.retain(|e| e.from != e.to);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn fold_system_graph_node(
    nodes_map: &mut BTreeMap<String, KbGraphNode>,
    canon_id: String,
    node_id: &str,
    kind: &'static str,
    label: String,
    aliases: Vec<String>,
    role: Option<String>,
    identity: Option<String>,
    verified: bool,
    source: Option<memoweave_domain::SourceRef>,
    entity: Option<EntityId>,
    time_label: Option<String>,
    availability: String,
) {
    match nodes_map.entry(canon_id.clone()) {
        Entry::Vacant(vacant) => {
            let mut clean_aliases = aliases;
            clean_aliases.retain(|a| !a.trim().eq_ignore_ascii_case(label.trim()));
            vacant.insert(KbGraphNode {
                id: canon_id,
                kind: kind.into(),
                label,
                summary: String::new(),
                tags: vec![],
                aliases: clean_aliases,
                project_id: None,
                role,
                identity,
                verified,
                archived: false,
                archived_at: None,
                archive_bucket: None,
                archive_reason: None,
                origin: "system".into(),
                evidence_count: u32::from(source.is_some()),
                source,
                entity,
                time_label,
                availability,
                matched: false,
            });
        }
        Entry::Occupied(mut occupied) => {
            let entry = occupied.get_mut();
            if canon_id == node_id {
                // Surviving canonical node arrived AFTER a merged-away source node seeded `entry`:
                // move the previous source label into `aliases` (deduped) and restore canonical label & metadata!
                let prev_label = std::mem::replace(&mut entry.label, label);
                if !prev_label.trim().is_empty()
                    && !prev_label.trim().eq_ignore_ascii_case(entry.label.trim())
                {
                    merge_unique(&mut entry.aliases, [prev_label]);
                }
                merge_unique(&mut entry.aliases, aliases);
                entry
                    .aliases
                    .retain(|a| !a.trim().eq_ignore_ascii_case(entry.label.trim()));
                entry.kind = kind.into();
                if source.is_some() {
                    entry.source = source;
                    entry.evidence_count = entry.evidence_count.saturating_add(1);
                }
                if entity.is_some() {
                    entry.entity = entity;
                }
                if time_label.is_some() {
                    entry.time_label = time_label;
                }
                entry.availability = availability;
                if role.is_some() {
                    entry.role = role;
                }
                if identity.is_some() {
                    entry.identity = identity;
                }
                entry.verified |= verified;
            } else {
                // Merged-away source node arriving after an existing entry: absorb label as alias & preserve metadata
                if !label.trim().is_empty()
                    && !label.trim().eq_ignore_ascii_case(entry.label.trim())
                {
                    merge_unique(&mut entry.aliases, [label]);
                }
                merge_unique(&mut entry.aliases, aliases);
                entry
                    .aliases
                    .retain(|a| !a.trim().eq_ignore_ascii_case(entry.label.trim()));
                if entry.role.is_none() {
                    entry.role = role;
                }
                if entry.identity.is_none() {
                    entry.identity = identity;
                }
                if entry.source.is_none() && source.is_some() {
                    entry.source = source;
                }
                if entry.entity.is_none() && entity.is_some() {
                    entry.entity = entity;
                }
                entry.verified |= verified;
            }
        }
    }
}

impl DesktopRoot {
    /// Build full merged KB Graph (system graph + SQLite KB nodes/edges/overrides/merges/archives).
    pub(crate) fn kb_list_graph_impl(&self, query: &KbGraphQuery) -> Result<KbGraphSnapshot, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "请先在「设置 → 记忆与资料 → 工作记忆与备份清理」开启本机工作记忆。",
            ));
        }
        let merges = self.kb.list_merges()?;
        let merges_with_labels = self.kb.list_merges_with_labels()?;
        let overrides = self.kb.list_overrides()?;
        let archives = self.kb.list_archives()?;
        let deleted_edges = self.kb.list_deleted_edges()?;
        let stored_nodes = self.kb.list_nodes(false)?;
        let stored_edges = self.kb.list_edges(false)?;
        let confirmed_meta = self.load_confirmed_people_meta();
        let sys_graph = match self.memory_graph(None, None) {
            Ok(DesktopView::MemoryGraph { graph }) => Some(graph),
            _ => None,
        };

        let mut sys_node_ids: BTreeSet<String> = BTreeSet::new();
        let mut sys_node_info: BTreeMap<String, (NodeKind, String)> = BTreeMap::new();
        let mut confirmed_person_by_name: BTreeMap<String, String> = BTreeMap::new();
        if let Some(ref graph) = sys_graph {
            for n in &graph.nodes {
                sys_node_ids.insert(n.id.clone());
                sys_node_info.insert(n.id.clone(), (n.kind, n.label.clone()));
                if n.kind != NodeKind::Person {
                    continue;
                }
                let is_confirmed = n.entity.is_some() || n.availability == "user_confirmed";
                if !is_confirmed {
                    continue;
                }
                let canon = KbStore::resolve_merge_target(&merges, &n.id);
                if overrides.get(&canon).is_some_and(|o| o.deleted)
                    || overrides.get(&n.id).is_some_and(|o| o.deleted)
                {
                    continue;
                }
                let full = n.label.trim().to_lowercase();
                if !full.is_empty() {
                    confirmed_person_by_name
                        .entry(full)
                        .or_insert_with(|| canon.clone());
                }
                let core = canonical_person_core_lower(&n.label);
                if core.chars().count() >= 2 {
                    confirmed_person_by_name
                        .entry(core)
                        .or_insert_with(|| canon.clone());
                }
                if let Some(eid) = n.entity
                    && let Ok(entry) = self.modules.memory.resolve_entity(eid)
                {
                    let ename = entry.entity.name.trim().to_lowercase();
                    if !ename.is_empty() {
                        confirmed_person_by_name
                            .entry(ename)
                            .or_insert_with(|| canon.clone());
                    }
                    let ecore = canonical_person_core_lower(&entry.entity.name);
                    if ecore.chars().count() >= 2 {
                        confirmed_person_by_name
                            .entry(ecore)
                            .or_insert_with(|| canon.clone());
                    }
                    for alias in entry.entity.aliases {
                        let al = alias.trim().to_lowercase();
                        if !al.is_empty() {
                            confirmed_person_by_name
                                .entry(al)
                                .or_insert_with(|| canon.clone());
                        }
                        let acore = canonical_person_core_lower(&alias);
                        if acore.chars().count() >= 2 {
                            confirmed_person_by_name
                                .entry(acore)
                                .or_insert_with(|| canon.clone());
                        }
                    }
                }
            }
        }

        let mut runtime_remaps: BTreeMap<String, String> = BTreeMap::new();
        let resolve_node_id = |raw_id: &str, remaps: &BTreeMap<String, String>| -> String {
            let mut cur = KbStore::resolve_merge_target(&merges, raw_id);
            for _ in 0..4 {
                let Some(next) = remaps.get(&cur) else {
                    break;
                };
                let resolved = KbStore::resolve_merge_target(&merges, next);
                if resolved == cur {
                    break;
                }
                cur = resolved;
            }
            cur
        };

        // Map BOTH surviving merge targets' own canonical names AND merged-away person names/cores
        // to their surviving canonical target ID (preferring confirmed `entity:` targets!) so
        // deleting a single source doc or having confirmed+unconfirmed mentions NEVER splits a person!
        let mut merged_name_to_target: BTreeMap<String, String> = BTreeMap::new();
        let mut merged_aliases_by_target: BTreeMap<String, Vec<String>> = BTreeMap::new();

        let mut surviving_targets: Vec<String> = merges_with_labels
            .iter()
            .map(|(_, target_id, _)| KbStore::resolve_merge_target(&merges, target_id))
            .filter(|canon| !overrides.get(canon).is_some_and(|o| o.deleted))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        // Process confirmed `entity:` targets first so they always take precedence as canonical target.
        surviving_targets.sort_by_key(|id| !id.starts_with("entity:"));

        for canon in &surviving_targets {
            let ov_opt = overrides.get(canon);
            let sn_opt = stored_nodes.iter().find(|sn| sn.id == *canon);
            let ent_opt = parse_entity_node_id(canon)
                .and_then(|eid| self.modules.memory.resolve_entity(eid).ok());
            let sys_opt = sys_node_info.get(canon);
            let is_person = canon.starts_with("person-mention:")
                || ov_opt.and_then(|o| o.kind.as_deref()) == Some("person")
                || sn_opt.is_some_and(|sn| sn.kind == "person")
                || ent_opt
                    .as_ref()
                    .is_some_and(|e| e.entity.kind == EntityKind::Person)
                || sys_opt.is_some_and(|(k, _)| *k == NodeKind::Person);
            if !is_person {
                continue;
            }
            let title_opt = ov_opt
                .and_then(|o| o.title.as_deref())
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .or_else(|| sn_opt.map(|sn| sn.title.clone()))
                .or_else(|| ent_opt.as_ref().map(|e| e.entity.name.clone()))
                .or_else(|| sys_opt.map(|(_, lbl)| lbl.clone()));

            let mut effective_canon = canon.clone();
            if let Some(ref title) = title_opt {
                let full_lower = title.trim().to_lowercase();
                let core_lower = canonical_person_core_lower(title);
                if !canon.starts_with("entity:")
                    && let Some(confirmed_id) = confirmed_person_by_name
                        .get(&full_lower)
                        .or_else(|| confirmed_person_by_name.get(&core_lower))
                    && confirmed_id != canon
                {
                    runtime_remaps.insert(canon.clone(), confirmed_id.clone());
                    effective_canon = confirmed_id.clone();
                }
                if !full_lower.is_empty() {
                    merged_name_to_target
                        .entry(full_lower)
                        .or_insert_with(|| effective_canon.clone());
                }
                if core_lower.chars().count() >= 2 {
                    merged_name_to_target
                        .entry(core_lower)
                        .or_insert_with(|| effective_canon.clone());
                }
            }
            let extra_aliases = ov_opt
                .and_then(|o| o.aliases.clone())
                .into_iter()
                .flatten()
                .chain(sn_opt.into_iter().flat_map(|sn| sn.aliases.clone()))
                .chain(ent_opt.into_iter().flat_map(|e| e.entity.aliases));
            for alias in extra_aliases {
                let al = alias.trim().to_lowercase();
                if !al.is_empty() {
                    merged_name_to_target
                        .entry(al)
                        .or_insert_with(|| effective_canon.clone());
                }
                let acore = canonical_person_core_lower(&alias);
                if acore.chars().count() >= 2 {
                    merged_name_to_target
                        .entry(acore)
                        .or_insert_with(|| effective_canon.clone());
                }
            }
        }

        for (_, target_id, merged_label) in &merges_with_labels {
            let canon = resolve_node_id(target_id, &runtime_remaps);
            if overrides.get(&canon).is_some_and(|o| o.deleted) {
                continue;
            }
            let full = merged_label.trim().to_owned();
            if !full.is_empty() {
                merged_name_to_target.insert(full.to_lowercase(), canon.clone());
                merged_aliases_by_target
                    .entry(canon.clone())
                    .or_default()
                    .push(full);
            }
            let (core, _) = parse_person_tokens(merged_label);
            let core_clean = core.trim().to_owned();
            if core_clean.chars().count() >= 2 {
                merged_name_to_target.insert(core_clean.to_lowercase(), canon.clone());
                merged_aliases_by_target
                    .entry(canon)
                    .or_default()
                    .push(core_clean);
            }
        }

        // Also fold orphaned legacy `person-mention:` overrides (e.g., from pre-0.1.27 profiles whose
        // anchor doc was deleted) by matching their canonical title core to the surviving person!
        for (nid, ov) in &overrides {
            if ov.deleted
                || !nid.starts_with("person-mention:")
                || sys_node_ids.contains(nid)
                || merges.contains_key(nid)
                || runtime_remaps.contains_key(nid)
            {
                continue;
            }
            if let Some(title) = ov.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                let full_lower = title.to_lowercase();
                let core_lower = canonical_person_core_lower(title);
                if let Some(target) = confirmed_person_by_name
                    .get(&full_lower)
                    .or_else(|| confirmed_person_by_name.get(&core_lower))
                    .or_else(|| merged_name_to_target.get(&full_lower))
                    .or_else(|| merged_name_to_target.get(&core_lower))
                    .cloned()
                    && target != *nid
                {
                    runtime_remaps.insert(nid.clone(), target);
                } else {
                    if !full_lower.is_empty() {
                        merged_name_to_target
                            .entry(full_lower)
                            .or_insert_with(|| nid.clone());
                    }
                    if core_lower.chars().count() >= 2 {
                        merged_name_to_target
                            .entry(core_lower)
                            .or_insert_with(|| nid.clone());
                    }
                }
            }
        }

        let mut nodes_map: BTreeMap<String, KbGraphNode> = BTreeMap::new();
        let mut raw_edges: Vec<KbGraphEdge> = Vec::new();

        // 1. Seed from base system memory_graph
        if let Some(graph) = sys_graph {
            for n in graph.nodes {
                let mut canon_id = resolve_node_id(&n.id, &runtime_remaps);
                if canon_id == n.id && n.kind == NodeKind::Person {
                    let full_lower = n.label.trim().to_lowercase();
                    let core_lower = canonical_person_core_lower(&n.label);
                    let is_unconfirmed = n.entity.is_none() && n.availability != "user_confirmed";
                    let mapped_target = merged_name_to_target
                        .get(&full_lower)
                        .or_else(|| merged_name_to_target.get(&core_lower))
                        .or_else(|| {
                            if is_unconfirmed {
                                confirmed_person_by_name
                                    .get(&full_lower)
                                    .or_else(|| confirmed_person_by_name.get(&core_lower))
                            } else {
                                None
                            }
                        });
                    if let Some(target) = mapped_target
                        && target != &n.id
                        && !(n.id.starts_with("entity:") && !target.starts_with("entity:"))
                    {
                        runtime_remaps.insert(n.id.clone(), target.clone());
                        canon_id = target.clone();
                    }
                }
                if overrides.get(&canon_id).is_some_and(|o| o.deleted)
                    || overrides.get(&n.id).is_some_and(|o| o.deleted)
                {
                    continue;
                }
                let is_person = n.kind == NodeKind::Person;
                let (identity, role) = if let Some(eid) = n.entity {
                    confirmed_meta
                        .get(&eid.to_string())
                        .cloned()
                        .unwrap_or((None, None))
                } else if is_person && n.source.is_some() {
                    self.unconfirmed_person_meta(&n)
                } else {
                    (None, None)
                };
                let aliases = n
                    .entity
                    .and_then(|eid| self.modules.memory.resolve_entity(eid).ok())
                    .map(|e| e.entity.aliases)
                    .unwrap_or_default();
                let verified = n.availability == "user_confirmed"
                    || n.availability == "available"
                    || n.availability == "original_available"
                    || n.availability == "keyframe_and_summary"
                    || n.availability == "keyframe_available"
                    || (!is_person && n.availability != "unconfirmed");
                fold_system_graph_node(
                    &mut nodes_map,
                    canon_id,
                    &n.id,
                    kind_to_str(n.kind),
                    n.label,
                    aliases,
                    role,
                    identity,
                    verified,
                    n.source,
                    n.entity,
                    n.time_label,
                    n.availability,
                );
            }
            for e in graph.edges {
                let from = resolve_node_id(&e.from, &runtime_remaps);
                let to = resolve_node_id(&e.to, &runtime_remaps);
                if from == to {
                    continue;
                }
                let rel = rel_enum_str(e.relation);
                let edge_id = format!("sys:{from}:{to}:{rel}");
                if deleted_edges.contains(&edge_id) || deleted_edges.contains(&e.evidence_key) {
                    continue;
                }
                raw_edges.push(KbGraphEdge {
                    id: edge_id,
                    from,
                    to,
                    relation: rel.into(),
                    relation_label: relation_to_label(rel),
                    note: None,
                    status: e.status,
                    evidence_key: e.evidence_key,
                    count: 1,
                    origin: "system".into(),
                });
            }
        }

        // 1b. Project confirmed non-redirected MemoryRepository entities so standalone
        //     confirmed projects/people/orgs are visible for editing, merging & undo even
        //     before they accumulate claim or observation edges.
        if let Ok(mem_entities) = self.modules.memory.list_entities(1000) {
            for rev in mem_entities {
                let ent = rev.entity;
                if ent.redirected_to.is_some() {
                    continue;
                }
                let raw_id = format!("entity:{}", ent.id);
                let canon_id = resolve_node_id(&raw_id, &runtime_remaps);
                if overrides.get(&canon_id).is_some_and(|o| o.deleted)
                    || overrides.get(&raw_id).is_some_and(|o| o.deleted)
                {
                    continue;
                }
                let kind_str = match ent.kind {
                    EntityKind::Person => "person",
                    EntityKind::Project => "project",
                    EntityKind::Organization => "topic",
                    EntityKind::Artifact => "document",
                };
                let (identity, role) = if ent.kind == EntityKind::Person {
                    confirmed_meta
                        .get(&ent.id.to_string())
                        .cloned()
                        .unwrap_or((None, None))
                } else {
                    (None, None)
                };
                fold_system_graph_node(
                    &mut nodes_map,
                    canon_id,
                    &raw_id,
                    kind_str,
                    ent.name,
                    ent.aliases,
                    role,
                    identity,
                    true,
                    None,
                    Some(ent.id),
                    None,
                    "user_confirmed".into(),
                );
            }
        }

        // 2. Overlay SQLite-persisted KB nodes (manual & curated)
        for sn in stored_nodes {
            let mut canon_id = resolve_node_id(&sn.id, &runtime_remaps);
            if canon_id == sn.id && sn.kind == "person" {
                let full_lower = sn.title.trim().to_lowercase();
                let core_lower = canonical_person_core_lower(&sn.title);
                let mapped_target = merged_name_to_target
                    .get(&full_lower)
                    .or_else(|| merged_name_to_target.get(&core_lower))
                    .or_else(|| {
                        if !sn.verified {
                            confirmed_person_by_name
                                .get(&full_lower)
                                .or_else(|| confirmed_person_by_name.get(&core_lower))
                        } else {
                            None
                        }
                    });
                if let Some(target) = mapped_target
                    && target != &sn.id
                {
                    runtime_remaps.insert(sn.id.clone(), target.clone());
                    canon_id = target.clone();
                }
            }
            if canon_id != sn.id {
                if let Some(target) = nodes_map.get_mut(&canon_id) {
                    if target.summary.trim().is_empty() && !sn.summary.trim().is_empty() {
                        target.summary = sn.summary;
                    }
                    merge_unique(&mut target.tags, sn.tags);
                    let canon_lower = target.label.trim().to_lowercase();
                    let sn_title = sn.title.trim().to_owned();
                    if !sn_title.is_empty() && sn_title.to_lowercase() != canon_lower {
                        merge_unique(&mut target.aliases, [sn_title]);
                    }
                    merge_unique(
                        &mut target.aliases,
                        sn.aliases.into_iter().filter(|a| {
                            !a.trim().is_empty() && a.trim().to_lowercase() != canon_lower
                        }),
                    );
                    if target.role.is_none() && sn.role.is_some() {
                        target.role = sn.role;
                    }
                    if target.identity.is_none() && sn.identity.is_some() {
                        target.identity = sn.identity;
                    }
                    if target.project_id.is_none() && sn.project_id.is_some() {
                        target.project_id = sn.project_id;
                    }
                    target.evidence_count =
                        target.evidence_count.max(sn.evidence_ids.len() as u32);
                }
                continue;
            }
            let entry = nodes_map.entry(sn.id.clone()).or_insert_with(|| KbGraphNode {
                id: sn.id.clone(),
                kind: sn.kind.clone(),
                label: sn.title.clone(),
                summary: sn.summary.clone(),
                tags: sn.tags.clone(),
                aliases: sn.aliases.clone(),
                project_id: sn.project_id.clone(),
                role: sn.role.clone(),
                identity: sn.identity.clone(),
                verified: sn.verified,
                archived: false,
                archived_at: None,
                archive_bucket: None,
                archive_reason: None,
                origin: sn.origin.clone(),
                source: None,
                entity: None,
                time_label: None,
                availability: if sn.verified { "available" } else { "unconfirmed" }.into(),
                evidence_count: sn.evidence_ids.len() as u32,
                matched: false,
            });
            entry.kind = sn.kind;
            entry.label = sn.title;
            entry.summary = sn.summary;
            entry.tags = sn.tags;
            merge_unique(&mut entry.aliases, sn.aliases);
            if sn.project_id.is_some() {
                entry.project_id = sn.project_id;
            }
            if sn.role.is_some() {
                entry.role = sn.role;
            }
            if sn.identity.is_some() {
                entry.identity = sn.identity;
            }
            entry.verified = sn.verified;
            entry.evidence_count = entry.evidence_count.max(sn.evidence_ids.len() as u32);
        }

        // 3. Apply overrides (edits & deletes on system nodes, plus remapped legacy overrides)
        for (nid, ov) in &overrides {
            let target_id = resolve_node_id(nid, &runtime_remaps);
            if ov.deleted {
                if target_id == *nid {
                    nodes_map.remove(nid);
                }
                continue;
            }
            if let Some(node) = nodes_map.get_mut(&target_id) {
                if target_id == *nid {
                    if let Some(k) = &ov.kind {
                        node.kind = k.clone();
                    }
                    if let Some(t) = &ov.title {
                        node.label = t.clone();
                    }
                    if let Some(s) = &ov.summary {
                        node.summary = s.clone();
                    }
                    if let Some(tags) = &ov.tags {
                        node.tags = tags.clone();
                    }
                    if let Some(aliases) = &ov.aliases {
                        node.aliases = aliases.clone();
                    }
                    if ov.project_id.is_some() {
                        node.project_id = ov.project_id.clone();
                    }
                    if ov.role.is_some() {
                        node.role = ov.role.clone();
                    }
                    if ov.identity.is_some() {
                        node.identity = ov.identity.clone();
                    }
                    if let Some(v) = ov.verified {
                        node.verified = v;
                        if v {
                            node.availability = "user_confirmed".into();
                        }
                    }
                    if let Some(evs) = &ov.evidence_ids {
                        node.evidence_count = node.evidence_count.max(evs.len() as u32);
                    }
                } else {
                    // Folded legacy override -> merge preserved metadata onto surviving canonical node
                    if let Some(aliases) = &ov.aliases {
                        merge_unique(&mut node.aliases, aliases.clone());
                    }
                    if let Some(tags) = &ov.tags {
                        merge_unique(&mut node.tags, tags.clone());
                    }
                    if let Some(s) = &ov.summary
                        && !s.trim().is_empty()
                        && node.summary.trim().is_empty()
                    {
                        node.summary = s.clone();
                    }
                    if node.project_id.is_none() && ov.project_id.is_some() {
                        node.project_id = ov.project_id.clone();
                    }
                    if node.role.is_none() && ov.role.is_some() {
                        node.role = ov.role.clone();
                    }
                    if node.identity.is_none() && ov.identity.is_some() {
                        node.identity = ov.identity.clone();
                    }
                    if ov.verified == Some(true) {
                        node.verified = true;
                        node.availability = "user_confirmed".into();
                    }
                }
            }
        }

        // 3b. Ensure surviving merged targets always carry their merged-in aliases & never self-alias
        for (target_id, extra_aliases) in &merged_aliases_by_target {
            let resolved_target = resolve_node_id(target_id, &runtime_remaps);
            if let Some(node) = nodes_map.get_mut(&resolved_target) {
                let canon_lower = node.label.trim().to_lowercase();
                merge_unique(
                    &mut node.aliases,
                    extra_aliases
                        .iter()
                        .filter(|a| a.trim().to_lowercase() != canon_lower)
                        .cloned(),
                );
            }
        }
        for node in nodes_map.values_mut() {
            if let Some(ref pid) = node.project_id {
                let resolved_pid = resolve_node_id(pid, &runtime_remaps);
                if resolved_pid != *pid {
                    node.project_id = Some(resolved_pid);
                }
            }
            let canon_lower = node.label.trim().to_lowercase();
            node.aliases
                .retain(|a| !a.trim().is_empty() && a.trim().to_lowercase() != canon_lower);
            if node.kind == "person" {
                if node.entity.is_some() || node.id.starts_with("entity:") {
                    node.verified = true;
                    node.availability = "user_confirmed".into();
                } else if node.id.starts_with("person-mention:") {
                    node.verified = false;
                    if node.availability == "user_confirmed" || node.availability == "available" {
                        node.availability = "unconfirmed".into();
                    }
                }
            }
        }

        // 4. Apply SQLite KB edges
        for se in stored_edges {
            if deleted_edges.contains(&se.id) {
                continue;
            }
            let from = resolve_node_id(&se.from_id, &runtime_remaps);
            let to = resolve_node_id(&se.to_id, &runtime_remaps);
            if from == to {
                continue;
            }
            raw_edges.push(KbGraphEdge {
                id: se.id.clone(),
                from,
                to,
                relation: se.relation.clone(),
                relation_label: se.relation_label,
                note: se.note,
                status: if se.origin == "manual" {
                    "kb_manual".into()
                } else {
                    "kb_curated".into()
                },
                evidence_key: format!("kb:{}", se.id),
                count: 1,
                origin: se.origin,
            });
        }

        // 5. Apply archive flags
        for node in nodes_map.values_mut() {
            if let Some(arch) = archives.get(&("node".into(), node.id.clone()))
                && arch.archived
            {
                node.archived = true;
                node.archived_at = arch.archived_at.clone();
                node.archive_bucket = arch.archive_bucket.clone();
                node.archive_reason = arch.archive_reason.clone();
            }
        }

        // 5b. Canonical coalescing of cross-origin automatic/projected exact-title duplicates
        //     (folder-imported + deep-parsed + curated) and incident edge remapping.
        coalesce_canonical_projected_nodes(&mut nodes_map, &mut raw_edges);

        let mut total_active_nodes = 0u32;
        let mut total_archived_nodes = 0u32;
        for node in nodes_map.values() {
            if node.archived {
                total_archived_nodes += 1;
            } else {
                total_active_nodes += 1;
            }
        }

        // 6. Deduplicate edges by (from, to, relation, relation_label) so distinct custom manual
        //    labels survive, while collapsing redundant non-manual project/belongs_to parallels.
        let mut edge_agg: BTreeMap<(String, String, String, String), KbGraphEdge> = BTreeMap::new();
        for edge in raw_edges {
            if edge.from == edge.to
                || !nodes_map.contains_key(&edge.from)
                || !nodes_map.contains_key(&edge.to)
            {
                continue;
            }
            let (rel_key, lbl_key) = if edge.origin != "manual"
                && matches!(edge.relation.as_str(), "project" | "belongs_to")
            {
                ("__auto_project_membership__".to_owned(), String::new())
            } else {
                (edge.relation.clone(), edge.relation_label.clone())
            };
            let key = (edge.from.clone(), edge.to.clone(), rel_key, lbl_key);
            edge_agg
                .entry(key)
                .and_modify(|existing| {
                    existing.count = existing.count.saturating_add(1);
                    if existing.origin == "system" && edge.origin != "system" {
                        existing.id = edge.id.clone();
                        existing.origin = edge.origin.clone();
                        existing.relation = edge.relation.clone();
                        existing.relation_label = edge.relation_label.clone();
                        if edge.note.is_some() {
                            existing.note = edge.note.clone();
                        }
                    } else if existing.relation == "project" && edge.relation == "belongs_to" {
                        existing.relation = edge.relation.clone();
                        existing.relation_label = edge.relation_label.clone();
                    }
                    if existing.status == "candidate_scope" && edge.status != "candidate_scope" {
                        existing.status = edge.status.clone();
                    }
                })
                .or_insert(edge);
        }
        let all_edges: Vec<KbGraphEdge> = edge_agg.into_values().collect();
        // Update evidence_count on nodes from system incident edges only (manual edges carry no source evidence).
        for edge in &all_edges {
            if edge.origin != "system" {
                continue;
            }
            if let Some(n) = nodes_map.get_mut(&edge.from) {
                n.evidence_count = n.evidence_count.max(1);
            }
            if let Some(n) = nodes_map.get_mut(&edge.to) {
                n.evidence_count = n.evidence_count.max(1);
            }
        }

        let all_nodes_vec: Vec<KbGraphNode> = nodes_map.values().cloned().collect();
        let duplicate_groups_count = detect_duplicate_groups(&all_nodes_vec).len() as u32;

        // 7. Apply archive_mode filter
        let include_unverified = query.include_unverified.unwrap_or(true);
        let mut allowed_ids: BTreeSet<String> = nodes_map
            .values()
            .filter(|n| match query.archive_mode {
                KbArchiveMode::Active => !n.archived,
                KbArchiveMode::Archived => n.archived,
                KbArchiveMode::All => true,
            })
            .filter(|n| include_unverified || n.verified || n.kind != "person")
            .map(|n| n.id.clone())
            .collect();

        // Filter by kinds, project_id, person_id, tag
        if !query.kinds.is_empty() {
            let kinds: BTreeSet<String> = query.kinds.iter().map(|k| k.to_lowercase()).collect();
            allowed_ids.retain(|id| {
                nodes_map
                    .get(id)
                    .is_some_and(|n| kinds.contains(&n.kind.to_lowercase()))
            });
        }
        if let Some(raw_pid) = query.project_id.as_deref().filter(|s| !s.trim().is_empty()) {
            let resolved_pid = resolve_node_id(raw_pid, &runtime_remaps);
            let pid = resolved_pid.as_str();
            let mut connected = BTreeSet::from([resolved_pid.clone()]);
            for e in &all_edges {
                if e.from == pid {
                    connected.insert(e.to.clone());
                } else if e.to == pid {
                    connected.insert(e.from.clone());
                }
            }
            for n in nodes_map.values() {
                if n.project_id.as_deref() == Some(pid) {
                    connected.insert(n.id.clone());
                }
            }
            allowed_ids.retain(|id| connected.contains(id));
        }
        if let Some(person_id) = query.person_id.as_deref().filter(|s| !s.trim().is_empty()) {
            let mut connected = BTreeSet::from([person_id.to_owned()]);
            for e in &all_edges {
                if e.from == person_id {
                    connected.insert(e.to.clone());
                } else if e.to == person_id {
                    connected.insert(e.from.clone());
                }
            }
            allowed_ids.retain(|id| connected.contains(id));
        }
        if let Some(tag) = query.tag.as_deref().filter(|s| !s.trim().is_empty()) {
            let needle = tag.trim().to_lowercase();
            allowed_ids.retain(|id| {
                nodes_map.get(id).is_some_and(|n| {
                    n.tags.iter().any(|t| t.to_lowercase().contains(&needle))
                })
            });
        }

        // 8. Full-text search across title, aliases, summary, tags, role, AND linked document body —
        // PRESERVING 1-hop connected neighbors and edges (GTFUNC-R16-08)!
        let mut matched_ids = Vec::new();
        if let Some(q) = query.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let needle = q.to_lowercase();
            let doc_bodies: BTreeMap<String, String> = self
                .readable_imported_docs()
                .into_iter()
                .map(|(s, _, body)| (format!("source:{}", s.idempotency_key()), body.to_lowercase()))
                .collect();
            let mut direct_matches = BTreeSet::new();
            for id in &allowed_ids {
                let Some(node) = nodes_map.get(id) else {
                    continue;
                };
                let hit = node.label.to_lowercase().contains(&needle)
                    || node.summary.to_lowercase().contains(&needle)
                    || node.aliases.iter().any(|a| a.to_lowercase().contains(&needle))
                    || node.tags.iter().any(|t| t.to_lowercase().contains(&needle))
                    || node.role.as_deref().is_some_and(|r| r.to_lowercase().contains(&needle))
                    || node.identity.as_deref().is_some_and(|i| i.to_lowercase().contains(&needle))
                    || doc_bodies.get(id).is_some_and(|b| b.contains(&needle));
                if hit {
                    direct_matches.insert(id.clone());
                }
            }
            // Expand to 1-hop connected neighbors within allowed_ids so edges are NEVER stripped!
            let mut subgraph = direct_matches.clone();
            for e in &all_edges {
                if direct_matches.contains(&e.from) && allowed_ids.contains(&e.to) {
                    subgraph.insert(e.to.clone());
                } else if direct_matches.contains(&e.to) && allowed_ids.contains(&e.from) {
                    subgraph.insert(e.from.clone());
                }
            }
            matched_ids = direct_matches.iter().cloned().collect();
            allowed_ids = subgraph;
        }

        let matched_set: BTreeSet<&str> = matched_ids.iter().map(String::as_str).collect();
        let nodes: Vec<KbGraphNode> = allowed_ids
            .iter()
            .filter_map(|id| {
                nodes_map.get(id).cloned().map(|mut n| {
                    n.matched = matched_set.contains(n.id.as_str());
                    n
                })
            })
            .collect();
        let edges: Vec<KbGraphEdge> = all_edges
            .into_iter()
            .filter(|e| allowed_ids.contains(&e.from) && allowed_ids.contains(&e.to))
            .collect();

        Ok(KbGraphSnapshot {
            nodes,
            edges,
            matched_ids,
            total_active_nodes,
            total_archived_nodes,
            duplicate_groups_count,
        })
    }

    pub(crate) fn kb_create_node_impl(&self, input: &KbCreateNodeInput) -> Result<KbGraphNode, UiError> {
        let kind = input.kind.trim().to_lowercase();
        if !valid_kb_node_kind(&kind) {
            return Err(error("invalid_node_kind", "不支持的知识节点类型。"));
        }
        let title = input.title.trim();
        if title.is_empty() || title.chars().count() > 160 {
            return Err(error("invalid_node_title", "节点名称不能为空且不超过 160 字。"));
        }
        let ts = now_ms();
        let id = format!("kb-node:{}", RunId::new());
        let stored = StoredKbNode {
            id: id.clone(),
            kind: kind.clone(),
            title: title.to_owned(),
            summary: input.summary.trim().chars().take(4000).collect(),
            tags: input.tags.iter().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
            aliases: input.aliases.iter().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
            project_id: input.project_id.clone().filter(|s| !s.trim().is_empty()),
            role: input.role.clone().filter(|s| !s.trim().is_empty()),
            identity: input.identity.clone().filter(|s| !s.trim().is_empty()),
            verified: true,
            origin: "manual".into(),
            evidence_ids: input.evidence_ids.clone(),
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        };
        self.kb.upsert_node(&stored)?;
        let mut project_edge = None;
        if let Some(pid) = &stored.project_id {
            let edge = StoredKbEdge {
                id: format!("kb-edge:{}", RunId::new()),
                from_id: id.clone(),
                to_id: pid.clone(),
                relation: "project".into(),
                relation_label: "属于项目".into(),
                note: None,
                origin: "manual".into(),
                evidence_ids: vec![],
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            };
            if self.kb.upsert_edge(&edge).is_ok() {
                project_edge = Some(edge);
            }
        }
        self.record_kb_undo(
            format!("新建节点「{}」", stored.title),
            crate::kb_undo::KbUndoOp::CreateNode {
                node: stored.clone(),
                project_edge,
            },
        );
        Ok(KbGraphNode {
            id,
            kind,
            label: stored.title,
            summary: stored.summary,
            tags: stored.tags,
            aliases: stored.aliases,
            project_id: stored.project_id,
            role: stored.role,
            identity: stored.identity,
            verified: true,
            archived: false,
            archived_at: None,
            archive_bucket: None,
            archive_reason: None,
            origin: "manual".into(),
            source: None,
            entity: None,
            time_label: None,
            availability: "available".into(),
            evidence_count: stored.evidence_ids.len() as u32,
            matched: false,
        })
    }

    pub(crate) fn kb_update_node_impl(&self, input: &KbUpdateNodeInput) -> Result<KbGraphNode, UiError> {
        self.kb_update_node_inner(input, true)
    }

    pub(crate) fn kb_update_node_inner(
        &self,
        input: &KbUpdateNodeInput,
        record_undo: bool,
    ) -> Result<KbGraphNode, UiError> {
        let node_id = input.node_id.trim();
        if node_id.is_empty() {
            return Err(error("invalid_node_id", "节点标识无效。"));
        }
        let ts = now_ms();
        let before_node = self
            .kb_list_graph_impl(&KbGraphQuery {
                archive_mode: KbArchiveMode::All,
                include_unverified: Some(true),
                ..Default::default()
            })
            .ok()
            .and_then(|snap| snap.nodes.into_iter().find(|n| n.id == node_id));
        let before_title = before_node.as_ref().map(|n| n.label.clone()).unwrap_or_default();
        let before_summary = before_node.as_ref().map(|n| n.summary.clone()).unwrap_or_default();
        let mut undo_op: Option<crate::kb_undo::KbUndoOp> = None;
        if let Some(mut stored) = self.kb.get_node(node_id)? {
            let before_stored = stored.clone();
            if let Some(k) = &input.kind {
                let k = k.trim().to_lowercase();
                if valid_kb_node_kind(&k) {
                    stored.kind = k;
                }
            }
            if let Some(t) = &input.title {
                let t = t.trim();
                if !t.is_empty() {
                    stored.title = t.chars().take(160).collect();
                }
            }
            if let Some(s) = &input.summary {
                stored.summary = s.trim().chars().take(4000).collect();
            }
            if let Some(tags) = &input.tags {
                stored.tags = tags.iter().map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect();
            }
            if let Some(aliases) = &input.aliases {
                stored.aliases = aliases.iter().map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect();
            }
            if let Some(pid) = &input.project_id {
                stored.project_id = pid.clone().filter(|s| !s.trim().is_empty());
            }
            if let Some(r) = &input.role {
                stored.role = r.clone().filter(|s| !s.trim().is_empty());
            }
            if let Some(i) = &input.identity {
                stored.identity = i.clone().filter(|s| !s.trim().is_empty());
            }
            if let Some(v) = input.verified {
                stored.verified = v;
            }
            let was_historical = before_stored
                .tags
                .iter()
                .any(|t| crate::kb_context::is_historical_tag(t))
                || (before_stored.updated_ms >= crate::kb_context::MIN_VALID_WORK_MS
                    && ts.saturating_sub(before_stored.updated_ms)
                        > crate::kb_context::HISTORICAL_STATUS_MS);
            let still_historical = stored
                .tags
                .iter()
                .any(|t| crate::kb_context::is_historical_tag(t));
            if (was_historical || still_historical)
                && before_stored.updated_ms >= crate::kb_context::MIN_VALID_WORK_MS
            {
                stored.updated_ms = before_stored.updated_ms;
            } else {
                stored.updated_ms = ts;
            }
            self.kb.upsert_node(&stored)?;
            if record_undo {
                undo_op = Some(crate::kb_undo::KbUndoOp::UpdateStoredNode {
                    before: before_stored,
                    after: stored,
                });
            }
        } else {
            // Update system-extracted node via persisted override (+ sync MemoryRepository person meta if entity!)
            let before_ov = self.kb.list_overrides()?.remove(node_id);
            let mut ov = before_ov.clone().unwrap_or_else(|| StoredNodeOverride {
                node_id: node_id.to_owned(),
                ..Default::default()
            });
            if let Some(k) = &input.kind {
                let k = k.trim().to_lowercase();
                if valid_kb_node_kind(&k) {
                    ov.kind = Some(k);
                }
            }
            if let Some(t) = &input.title
                && !t.trim().is_empty()
            {
                ov.title = Some(t.trim().chars().take(160).collect());
            }
            if let Some(s) = &input.summary {
                ov.summary = Some(s.trim().chars().take(4000).collect());
            }
            if let Some(tags) = &input.tags {
                ov.tags = Some(tags.iter().map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect());
            }
            if let Some(aliases) = &input.aliases {
                ov.aliases = Some(aliases.iter().map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect());
            }
            if let Some(pid) = &input.project_id {
                ov.project_id = pid.clone().filter(|s| !s.trim().is_empty());
            }
            if let Some(r) = &input.role {
                ov.role = r.clone().filter(|s| !s.trim().is_empty());
            }
            if let Some(i) = &input.identity {
                ov.identity = i.clone().filter(|s| !s.trim().is_empty());
            }
            if let Some(v) = input.verified {
                ov.verified = Some(v);
            }
            ov.deleted = false;
            ov.updated_ms = ts;
            self.kb.upsert_override(&ov)?;
            if record_undo {
                undo_op = Some(crate::kb_undo::KbUndoOp::UpdateNodeOverride {
                    node_id: node_id.to_owned(),
                    before: before_ov,
                    after: ov.clone(),
                });
            }
            if let Some(raw_eid) = node_id.strip_prefix("entity:")
                && let Ok(uuid) = uuid::Uuid::parse_str(raw_eid)
                && let Ok(eid) = EntityId::try_from(uuid)
            {
                self.save_confirmed_person_meta(eid, ov.identity.as_deref(), ov.role.as_deref());
            }
        }
        let snap = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let updated = snap.nodes
            .into_iter()
            .find(|n| n.id == node_id)
            .ok_or_else(|| error("node_not_found", "未找到更新后的知识节点。"))?;
        if let Some(op) = undo_op {
            self.record_kb_undo(format!("编辑节点「{}」", updated.label), op);
        }
        self.enqueue_edit_hotword_suggestions(
            &before_title,
            &updated.label,
            &before_summary,
            &updated.summary,
            Some(&updated.label),
        );
        Ok(updated)
    }

    fn resolve_kb_node_display_title(
        &self,
        node_id: &str,
        stored: Option<&StoredKbNode>,
        override_rec: Option<&StoredNodeOverride>,
    ) -> String {
        if let Some(title) = override_rec
            .and_then(|ov| ov.title.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return title.to_owned();
        }
        if let Some(title) = stored.map(|n| n.title.trim()).filter(|s| !s.is_empty()) {
            return title.to_owned();
        }
        if let Ok(snap) = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        }) && let Some(node) = snap.nodes.into_iter().find(|n| n.id == node_id)
        {
            let title = node.label.trim();
            if !title.is_empty() {
                return title.to_owned();
            }
        }
        if let Some(eid) = parse_entity_node_id(node_id)
            && let Ok(entry) = self.modules.memory.resolve_entity(eid)
        {
            let title = entry.entity.name.trim();
            if !title.is_empty() {
                return title.to_owned();
            }
        }
        node_id.to_owned()
    }

    pub(crate) fn kb_delete_node_impl(&self, node_id: &str) -> Result<KbDeleteResult, UiError> {
        let stored = self.kb.get_node(node_id)?;
        let is_stored = stored.is_some();
        let override_rec = self.kb.list_overrides()?.remove(node_id);
        let display_title =
            self.resolve_kb_node_display_title(node_id, stored.as_ref(), override_rec.as_ref());
        let before_override = if is_stored { None } else { override_rec };
        let incident_edge_ids: Vec<String> = self
            .kb
            .list_edges(false)?
            .into_iter()
            .filter(|e| e.from_id == node_id || e.to_id == node_id)
            .map(|e| e.id)
            .collect();
        let (restore_token, cascaded_edges) = self.kb.soft_delete_node(node_id)?;
        self.record_kb_undo(
            format!("删除节点「{display_title}」"),
            crate::kb_undo::KbUndoOp::DeleteNode {
                node_id: node_id.to_owned(),
                is_stored,
                before_override,
                incident_edge_ids,
            },
        );
        Ok(KbDeleteResult {
            deleted_id: node_id.to_owned(),
            restore_token,
            cascaded_edges,
        })
    }

    pub(crate) fn kb_restore_node_impl(&self, restore_token: &str) -> Result<KbGraphNode, UiError> {
        let restored_id = self.kb.restore_node(restore_token)?;
        let snap = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        snap.nodes
            .into_iter()
            .find(|n| n.id == restored_id)
            .ok_or_else(|| error("node_not_found", "已恢复节点但当前视图不可见。"))
    }

    pub(crate) fn kb_create_edge_impl(&self, input: &KbCreateEdgeInput) -> Result<KbGraphEdge, UiError> {
        let from = input.source_id.trim();
        let to = input.target_id.trim();
        if from.is_empty() || to.is_empty() || from == to {
            return Err(error("invalid_edge", "请选择两个不同的知识节点建立关系。"));
        }
        let label = input.relation_label.trim();
        if label.is_empty() || label.chars().count() > 64 || label.chars().any(char::is_control) {
            return Err(error("invalid_edge_label", "关系标签不能为空、不含控制字符且不超过 64 字。"));
        }
        let relation = match input.relation.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(r) if r.chars().count() > 64 || r.chars().any(char::is_control) => {
                return Err(error("invalid_edge", "关系类型格式无效。"));
            }
            Some(r) => r.to_owned(),
            None => match label {
                "负责" => "owner",
                "依赖" => "depends_on",
                "属于项目" => "project",
                "参与" => "participant",
                "决策" => "decision",
                _ => "custom",
            }
            .to_owned(),
        };
        let ts = now_ms();
        let id = format!("kb-edge:{}", RunId::new());
        let stored = StoredKbEdge {
            id: id.clone(),
            from_id: from.to_owned(),
            to_id: to.to_owned(),
            relation: relation.clone(),
            relation_label: label.to_owned(),
            note: input.note.clone().filter(|s| !s.trim().is_empty()),
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        };
        self.kb.upsert_edge(&stored)?;
        self.record_kb_undo(
            format!("新建关系「{}」", stored.relation_label),
            crate::kb_undo::KbUndoOp::CreateEdge { edge: stored.clone() },
        );
        Ok(KbGraphEdge {
            id: id.clone(),
            from: stored.from_id,
            to: stored.to_id,
            relation,
            relation_label: stored.relation_label,
            note: stored.note,
            status: "kb_manual".into(),
            evidence_key: format!("kb:{id}"),
            count: 1,
            origin: "manual".into(),
        })
    }

    pub(crate) fn kb_update_edge_impl(&self, input: &KbUpdateEdgeInput) -> Result<KbGraphEdge, UiError> {
        let mut edges = self.kb.list_edges(false)?;
        let Some(mut edge) = edges.drain(..).find(|e| e.id == input.edge_id) else {
            return Err(error("edge_not_found", "未找到可编辑的知识关系。"));
        };
        if let Some(rel) = &input.relation {
            let trimmed = rel.trim();
            if !trimmed.is_empty() {
                if trimmed.chars().count() > 64 || trimmed.chars().any(char::is_control) {
                    return Err(error("invalid_edge", "关系类型格式无效。"));
                }
                edge.relation = trimmed.to_owned();
            }
        }
        if let Some(lbl) = &input.relation_label {
            let trimmed = lbl.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 64 || trimmed.chars().any(char::is_control) {
                return Err(error("invalid_edge_label", "关系标签不能为空、不含控制字符且不超过 64 字。"));
            }
            edge.relation_label = trimmed.to_owned();
        }
        if let Some(note) = &input.note {
            edge.note = note.clone().filter(|s| !s.trim().is_empty());
        }
        edge.updated_ms = now_ms();
        self.kb.upsert_edge(&edge)?;
        Ok(KbGraphEdge {
            id: edge.id.clone(),
            from: edge.from_id,
            to: edge.to_id,
            relation: edge.relation,
            relation_label: edge.relation_label,
            note: edge.note,
            status: if edge.origin == "manual" { "kb_manual" } else { "kb_curated" }.into(),
            evidence_key: format!("kb:{}", edge.id),
            count: 1,
            origin: edge.origin,
        })
    }

    pub(crate) fn kb_delete_edge_impl(&self, edge_id: &str) -> Result<String, UiError> {
        let before_stored = self
            .kb
            .list_edges(false)?
            .into_iter()
            .find(|e| e.id == edge_id);
        self.kb.mark_edge_deleted(edge_id)?;
        let lbl = before_stored
            .as_ref()
            .map(|e| format!("删除关系「{}」", e.relation_label))
            .unwrap_or_else(|| "删除关系".into());
        self.record_kb_undo(
            lbl,
            crate::kb_undo::KbUndoOp::DeleteEdge {
                edge_id: edge_id.to_owned(),
                before_stored,
            },
        );
        Ok(edge_id.to_owned())
    }

    pub(crate) fn kb_merge_nodes_impl(
        &self,
        keep_id: &str,
        merge_ids: &[String],
    ) -> Result<KbMergeNodesResult, UiError> {
        let (res, _) = self.kb_merge_nodes_inner(keep_id, merge_ids, true)?;
        Ok(res)
    }

    pub(crate) fn kb_merge_nodes_inner(
        &self,
        keep_id: &str,
        merge_ids: &[String],
        record_undo: bool,
    ) -> Result<(KbMergeNodesResult, crate::kb_undo::KbUndoOp), UiError> {
        let before = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let keep_node = before
            .nodes
            .iter()
            .find(|n| n.id == keep_id)
            .cloned()
            .ok_or_else(|| error("node_not_found", "未找到保留的主节点。"))?;
        let mut to_merge: Vec<KbGraphNode> = merge_ids
            .iter()
            .filter(|id| id.as_str() != keep_id)
            .filter_map(|id| before.nodes.iter().find(|n| &n.id == id).cloned())
            .collect();
        if to_merge.is_empty() {
            return Err(error("invalid_merge", "请至少选择一个要合并的重复节点。"));
        }
        // When merging a person (e.g., `知微 · 主持人` into `林知微`), also sweep any sibling
        // unconfirmed mentions sharing the exact same normalized core name (e.g., `知微 · 即林知微`)
        // so duplicate candidate mentions NEVER resurface after merge!
        if keep_node.kind == "person" {
            let mut merged_cores: BTreeSet<String> = BTreeSet::new();
            for m in &to_merge {
                let (core, _) = parse_person_tokens(&m.label);
                if core.chars().count() >= 2 {
                    merged_cores.insert(core.to_lowercase());
                }
            }
            let already: BTreeSet<String> = to_merge.iter().map(|m| m.id.clone()).collect();
            for cand in &before.nodes {
                if cand.kind != "person"
                    || cand.id == keep_id
                    || already.contains(&cand.id)
                    || (cand.verified && !cand.id.starts_with("person-mention:"))
                {
                    continue;
                }
                let (core, _) = parse_person_tokens(&cand.label);
                if merged_cores.contains(&core.to_lowercase()) {
                    to_merge.push(cand.clone());
                }
            }
        }

        // Union aliases, tags, summaries, role, identity into keep_node
        let mut aliases = keep_node.aliases.clone();
        let mut tags = keep_node.tags.clone();
        let mut summaries = Vec::new();
        if !keep_node.summary.trim().is_empty() {
            summaries.push(keep_node.summary.clone());
        }
        let mut role = keep_node.role.clone();
        let mut identity = keep_node.identity.clone();
        let mut merged_pairs = Vec::new();
        let mut redirected_entities: Vec<(EntityId, EntityId)> = Vec::new();
        for m in &to_merge {
            if !m.label.eq_ignore_ascii_case(&keep_node.label) {
                merge_unique(&mut aliases, [m.label.clone()]);
            }
            let (core, _) = parse_person_tokens(&m.label);
            if core.chars().count() >= 2 && !core.eq_ignore_ascii_case(&keep_node.label) {
                merge_unique(&mut aliases, [core]);
            }
            merge_unique(&mut aliases, m.aliases.clone());
            merge_unique(&mut tags, m.tags.clone());
            if !m.summary.trim().is_empty() && !summaries.contains(&m.summary) {
                summaries.push(m.summary.clone());
            }
            if role.is_none() {
                role = m.role.clone();
            }
            if identity.is_none() {
                identity = m.identity.clone();
            }
            merged_pairs.push((m.id.clone(), m.label.clone()));

            // If both are core MemoryRepository entities of same kind, redirect in MemoryRepository too!
            if let (Some(keep_eid), Some(merge_eid)) = (keep_node.entity, m.entity)
                && keep_eid != merge_eid
                && let Ok(stamp) = self.profile.policy().cache_stamp()
                && let Ok(from_ent) = self.modules.memory.entity(merge_eid)
                && self
                    .modules
                    .memory
                    .merge_entities(&from_ent.revision, keep_eid, stamp.epochs)
                    .is_ok()
            {
                redirected_entities.push((merge_eid, keep_eid));
            }
        }

        let merged_id_list: Vec<String> = merged_pairs.iter().map(|(id, _)| id.clone()).collect();
        let merged_id_set: BTreeSet<&str> = merged_id_list.iter().map(String::as_str).collect();
        let chained_merges_before: Vec<(String, String, String)> = self
            .kb
            .list_merges_with_labels()
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, tgt, _)| merged_id_set.contains(tgt.as_str()))
            .collect();
        let mut before_merged_nodes = Vec::new();
        for mid in &merged_id_list {
            if let Ok(Some(sn)) = self.kb.get_node(mid) {
                before_merged_nodes.push(sn);
            }
        }
        let before_keep_node = self.kb.get_node(keep_id).ok().flatten();
        let before_keep_override = if before_keep_node.is_none() {
            self.kb.list_overrides().ok().and_then(|mut m| m.remove(keep_id))
        } else {
            None
        };
        let before_edges: Vec<StoredKbEdge> = self
            .kb
            .list_edges(false)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| merged_id_set.contains(e.from_id.as_str()) || merged_id_set.contains(e.to_id.as_str()))
            .collect();
        let tracked_edge_ids: BTreeSet<String> = before_edges.iter().map(|e| e.id.clone()).collect();
        let all_timeline_before = self.kb.list_timeline_entries(false).unwrap_or_default();
        let before_timeline_persons: Vec<(EntityId, Vec<String>)> = all_timeline_before
            .iter()
            .filter(|e| e.person_ids.iter().any(|p| merged_id_set.contains(p.as_str())))
            .map(|e| (e.id, e.person_ids.clone()))
            .collect();
        let before_project_nodes: Vec<(String, Option<String>)> = self
            .kb
            .list_nodes(false)
            .unwrap_or_default()
            .into_iter()
            .filter(|n| {
                n.project_id
                    .as_deref()
                    .is_some_and(|p| merged_id_set.contains(p))
            })
            .map(|n| (n.id, n.project_id))
            .collect();
        let before_project_overrides: Vec<(String, Option<String>)> = self
            .kb
            .list_overrides()
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, ov)| {
                ov.project_id
                    .as_deref()
                    .is_some_and(|p| merged_id_set.contains(p))
            })
            .map(|(nid, ov)| (nid, ov.project_id))
            .collect();
        let before_timeline_projects: Vec<(EntityId, Option<String>)> = all_timeline_before
            .iter()
            .filter(|e| {
                e.project_id
                    .as_deref()
                    .is_some_and(|p| merged_id_set.contains(p))
            })
            .map(|e| (e.id, e.project_id.clone()))
            .collect();
        let rewired_edges = self.kb.record_merges(keep_id, &merged_pairs)?;
        let _ = self.kb.rewrite_timeline_person_ids(&merged_id_list, keep_id);
        if !before_project_nodes.is_empty()
            || !before_project_overrides.is_empty()
            || !before_timeline_projects.is_empty()
        {
            let _ = self.kb.rewrite_merged_project_ids(&merged_id_list, keep_id);
        }
        let merged_summary = summaries.join("\n");
        let existing_custom_title = self
            .kb
            .list_overrides()?
            .get(keep_id)
            .and_then(|ov| ov.title.clone())
            .filter(|t| !t.trim().is_empty());
        let canonical_title = existing_custom_title.or_else(|| {
            let trimmed = keep_node.label.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        });
        if let Some(ref ct) = canonical_title {
            aliases.retain(|a| !a.trim().eq_ignore_ascii_case(ct.trim()));
        }
        let keep_is_unconfirmed_mention = keep_node.kind == "person"
            && keep_node.entity.is_none()
            && keep_id.starts_with("person-mention:");
        let kept_node = self.kb_update_node_inner(
            &KbUpdateNodeInput {
                node_id: keep_id.to_owned(),
                kind: None,
                title: canonical_title,
                summary: Some(merged_summary),
                tags: Some(tags),
                aliases: Some(aliases),
                project_id: None,
                role: role.map(Some),
                identity: identity.map(Some),
                verified: if keep_is_unconfirmed_mention {
                    None
                } else {
                    Some(true)
                },
            },
            false,
        )?;
        let after_keep_node = self.kb.get_node(keep_id).ok().flatten();
        let after_keep_override = if after_keep_node.is_none() {
            self.kb.list_overrides().ok().and_then(|mut m| m.remove(keep_id))
        } else {
            None
        };
        let after_edges: Vec<StoredKbEdge> = self
            .kb
            .list_edges(true)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| tracked_edge_ids.contains(&e.id))
            .collect();
        let tracked_tl_ids: BTreeSet<EntityId> = before_timeline_persons.iter().map(|(id, _)| *id).collect();
        let after_timeline_persons: Vec<(EntityId, Vec<String>)> = self
            .kb
            .list_timeline_entries(false)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| tracked_tl_ids.contains(&e.id))
            .map(|e| (e.id, e.person_ids))
            .collect();
        let after_project_nodes: Vec<(String, Option<String>)> = before_project_nodes
            .iter()
            .map(|(nid, _)| (nid.clone(), Some(keep_id.to_owned())))
            .collect();
        let after_project_overrides: Vec<(String, Option<String>)> = before_project_overrides
            .iter()
            .map(|(nid, _)| (nid.clone(), Some(keep_id.to_owned())))
            .collect();
        let after_timeline_projects: Vec<(EntityId, Option<String>)> = before_timeline_projects
            .iter()
            .map(|(eid, _)| (*eid, Some(keep_id.to_owned())))
            .collect();
        let undo_op = crate::kb_undo::KbUndoOp::MergeNodes {
            keep_id: keep_id.to_owned(),
            merged_pairs,
            redirected_entities,
            chained_merges_before,
            before_merged_nodes,
            before_keep_node,
            after_keep_node,
            before_keep_override,
            after_keep_override,
            before_edges,
            after_edges,
            before_timeline_persons,
            after_timeline_persons,
            before_project_nodes,
            after_project_nodes,
            before_project_overrides,
            after_project_overrides,
            before_timeline_projects,
            after_timeline_projects,
            proposal_id: None,
        };
        if record_undo {
            self.record_kb_undo(format!("合并实体至「{}」", kept_node.label), undo_op.clone());
        }
        Ok((
            KbMergeNodesResult {
                kept_node,
                merged_ids: merged_id_list,
                rewired_edges,
            },
            undo_op,
        ))
    }

    pub(crate) fn split_memory_entity_for_undo(&self, from_eid: EntityId) {
        let Ok(stamp) = self.profile.policy().cache_stamp() else {
            return;
        };
        if let Ok(ent) = self.modules.memory.entity(from_eid)
            && ent.entity.redirected_to.is_some()
        {
            let _ = self
                .modules
                .memory
                .split_entity(&ent.revision, stamp.epochs);
        }
    }

    pub(crate) fn merge_memory_entity_for_redo(&self, from_eid: EntityId, keep_eid: EntityId) {
        let Ok(stamp) = self.profile.policy().cache_stamp() else {
            return;
        };
        if let Ok(ent) = self.modules.memory.entity(from_eid)
            && ent.entity.redirected_to != Some(keep_eid)
        {
            let _ = self
                .modules
                .memory
                .merge_entities(&ent.revision, keep_eid, stamp.epochs);
        }
    }
}
