//! Knowledge Base entity merge redirection, person-ID migration, and project-ID rewrites.
use super::*;

impl KbStore {
    pub fn record_merges(
        &self,
        keep_id: &str,
        merged: &[(String, String)],
    ) -> Result<u32, UiError> {
        let ts = now_ms();
        let merged_set: BTreeSet<&str> = merged.iter().map(|(id, _)| id.as_str()).collect();
        let edges = self.list_edges(false)?;
        let mut rewired = 0u32;
        self.commit("merge_nodes", &(keep_id, merged), |tx| {
            for (mid, label) in merged {
                if mid == keep_id {
                    continue;
                }
                tx.execute(
                    "INSERT OR REPLACE INTO kbg_node_merges(merged_id,target_id,merged_label,merged_ms) VALUES(?1,?2,?3,?4)",
                    rusqlite::params![mid, keep_id, label, ts],
                )?;
                tx.execute(
                    "UPDATE kbg_nodes SET deleted=1, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![mid, ts],
                )?;
                remove_node_index_tx(tx, mid)?;
                tx.execute(
                    "UPDATE kbg_node_merges SET target_id=?1 WHERE target_id=?2",
                    rusqlite::params![keep_id, mid],
                )?;
            }
            let mut seen_pairs: BTreeSet<(String, String, String)> = BTreeSet::new();
            for e in &edges {
                if !merged_set.contains(e.from_id.as_str())
                    && !merged_set.contains(e.to_id.as_str())
                    && e.from_id != e.to_id
                {
                    seen_pairs.insert((e.from_id.clone(), e.to_id.clone(), e.relation.clone()));
                }
            }
            for e in &edges {
                let nf = if merged_set.contains(e.from_id.as_str()) {
                    keep_id.to_owned()
                } else {
                    e.from_id.clone()
                };
                let nt = if merged_set.contains(e.to_id.as_str()) {
                    keep_id.to_owned()
                } else {
                    e.to_id.clone()
                };
                if nf == nt {
                    tx.execute(
                        "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                        rusqlite::params![e.id, ts],
                    )?;
                    rewired += 1;
                } else if nf != e.from_id || nt != e.to_id {
                    if !seen_pairs.insert((nf.clone(), nt.clone(), e.relation.clone())) {
                        tx.execute(
                            "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                            rusqlite::params![e.id, ts],
                        )?;
                    } else {
                        tx.execute(
                            "UPDATE kbg_edges SET from_id=?2, to_id=?3, updated_ms=?4 WHERE id=?1",
                            rusqlite::params![e.id, nf, nt, ts],
                        )?;
                    }
                    rewired += 1;
                }
            }
            Ok(serde_json::json!({"keep_id": keep_id, "rewired": rewired}))
        })?;
        Ok(rewired)
    }

    pub fn list_merges(&self) -> Result<BTreeMap<String, String>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT merged_id, target_id FROM kbg_node_merges",
                    [],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().collect())
    }

    pub fn list_merges_with_labels(&self) -> Result<Vec<(String, String, String)>, UiError> {
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT merged_id, target_id, merged_label FROM kbg_node_merges",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
            })
            .map_err(|_| kb_err())
    }

    pub fn redirect_person_node_ids(
        &self,
        old_ids: &[String],
        new_id: &str,
        canonical_name: &str,
    ) -> Result<(), UiError> {
        let targets: BTreeSet<&str> = old_ids
            .iter()
            .map(String::as_str)
            .filter(|id| *id != new_id && id.starts_with("person-mention:"))
            .collect();
        if targets.is_empty() {
            return Ok(());
        }
        let merges = self.list_merges()?;
        let overrides = self.list_overrides()?;
        let edges = self.list_edges(false)?;
        let has_merge = merges.values().any(|t| targets.contains(t.as_str()));
        let has_override = targets.iter().any(|id| overrides.contains_key(*id));
        let has_edge = edges
            .iter()
            .any(|e| targets.contains(e.from_id.as_str()) || targets.contains(e.to_id.as_str()));
        if !has_merge && !has_override && !has_edge {
            return Ok(());
        }
        let ts = now_ms();
        let merged_override = if has_override {
            let mut dst = overrides.get(new_id).cloned().unwrap_or_else(|| StoredNodeOverride {
                node_id: new_id.to_owned(),
                ..Default::default()
            });
            let canon_lower = canonical_name.trim().to_lowercase();
            let mut merged_any = false;
            for old_id in &targets {
                let Some(ov) = overrides.get(*old_id).filter(|o| !o.deleted) else {
                    continue;
                };
                merged_any = true;
                if dst.kind.is_none() {
                    dst.kind = ov.kind.clone().or_else(|| Some("person".into()));
                }
                if dst.title.as_deref().is_none_or(|t| t.trim().is_empty()) {
                    dst.title = ov.title.clone();
                }
                if dst.summary.as_deref().is_none_or(|s| s.trim().is_empty()) {
                    dst.summary = ov.summary.clone();
                }
                if dst.project_id.is_none() {
                    dst.project_id = ov.project_id.clone();
                }
                if dst.role.is_none() {
                    dst.role = ov.role.clone();
                }
                if dst.identity.is_none() {
                    dst.identity = ov.identity.clone();
                }
                if let Some(src_aliases) = &ov.aliases {
                    let list = dst.aliases.get_or_insert_with(Vec::new);
                    for raw in src_aliases {
                        let clean = raw.trim().to_owned();
                        let lower = clean.to_lowercase();
                        if !clean.is_empty()
                            && lower != canon_lower
                            && !list.iter().any(|a| a.trim().to_lowercase() == lower)
                        {
                            list.push(clean);
                        }
                    }
                }
                if let Some(src_tags) = &ov.tags {
                    let list = dst.tags.get_or_insert_with(Vec::new);
                    for t in src_tags {
                        if !list.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                            list.push(t.clone());
                        }
                    }
                }
                if let Some(src_ev) = &ov.evidence_ids {
                    let list = dst.evidence_ids.get_or_insert_with(Vec::new);
                    for ev in src_ev {
                        if !list.contains(ev) {
                            list.push(ev.clone());
                        }
                    }
                }
            }
            if merged_any {
                if dst.title.as_deref().is_none_or(|t| t.trim().is_empty())
                    && !canonical_name.trim().is_empty()
                {
                    dst.title = Some(canonical_name.trim().to_owned());
                }
                dst.verified = Some(true);
                dst.deleted = false;
                dst.updated_ms = ts;
                Some(dst)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(ov) = merged_override {
            self.upsert_override(&ov)?;
        }
        let target_vec: Vec<&str> = targets.iter().copied().collect();
        self.commit("redirect_person_ids", &(new_id, &target_vec), |tx| {
            for old_id in &targets {
                tx.execute(
                    "UPDATE kbg_node_merges SET target_id=?1 WHERE target_id=?2 AND merged_id!=?1",
                    rusqlite::params![new_id, old_id],
                )?;
                tx.execute(
                    "DELETE FROM kbg_node_merges WHERE merged_id=?1 AND target_id=?2",
                    rusqlite::params![new_id, old_id],
                )?;
                tx.execute(
                    "DELETE FROM kbg_node_overrides WHERE node_id=?1 AND deleted=0",
                    rusqlite::params![old_id],
                )?;
            }
            tx.execute(
                "DELETE FROM kbg_node_merges WHERE merged_id=?1 AND target_id=?1",
                rusqlite::params![new_id],
            )?;
            if has_edge {
                let mut seen: BTreeSet<(String, String, String)> = BTreeSet::new();
                for e in &edges {
                    if !targets.contains(e.from_id.as_str())
                        && !targets.contains(e.to_id.as_str())
                        && e.from_id != e.to_id
                    {
                        seen.insert((e.from_id.clone(), e.to_id.clone(), e.relation.clone()));
                    }
                }
                for e in &edges {
                    let nf = if targets.contains(e.from_id.as_str()) {
                        new_id
                    } else {
                        &e.from_id
                    };
                    let nt = if targets.contains(e.to_id.as_str()) {
                        new_id
                    } else {
                        &e.to_id
                    };
                    if nf == nt
                        || ((nf != e.from_id || nt != e.to_id)
                            && !seen.insert((nf.into(), nt.into(), e.relation.clone())))
                    {
                        tx.execute(
                            "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                            rusqlite::params![e.id, ts],
                        )?;
                    } else if nf != e.from_id || nt != e.to_id {
                        tx.execute(
                            "UPDATE kbg_edges SET from_id=?2, to_id=?3, updated_ms=?4 WHERE id=?1",
                            rusqlite::params![e.id, nf, nt, ts],
                        )?;
                    }
                }
            }
            Ok(serde_json::json!({"new_id": new_id, "count": target_vec.len()}))
        })?;
        Ok(())
    }

    pub fn rewrite_timeline_person_ids(
        &self,
        merged_ids: &[String],
        keep_id: &str,
    ) -> Result<(), UiError> {
        if merged_ids.is_empty() {
            return Ok(());
        }
        let merged_set: BTreeSet<&str> = merged_ids.iter().map(String::as_str).collect();
        let entries = self.list_timeline_entries(false)?;
        let ts = now_ms();
        let mut updated = Vec::new();
        for mut entry in entries {
            if !entry
                .person_ids
                .iter()
                .any(|pid| merged_set.contains(pid.as_str()))
            {
                continue;
            }
            let mut next = Vec::with_capacity(entry.person_ids.len());
            for pid in &entry.person_ids {
                let target = if merged_set.contains(pid.as_str()) {
                    keep_id.to_owned()
                } else {
                    pid.clone()
                };
                if !next.contains(&target) {
                    next.push(target);
                }
            }
            entry.person_ids = next;
            entry.updated_ms = ts;
            updated.push(entry);
        }
        if !updated.is_empty() {
            let _ = self.upsert_timeline_entries_batch(&updated, "rewrite_timeline_people", false);
        }
        Ok(())
    }

    pub fn rewrite_merged_project_ids(
        &self,
        merged_ids: &[String],
        keep_id: &str,
    ) -> Result<(), UiError> {
        if merged_ids.is_empty() {
            return Ok(());
        }
        self.commit("rewrite_project_ids", &(keep_id, merged_ids), |tx| {
            for mid in merged_ids {
                if mid == keep_id {
                    continue;
                }
                tx.execute(
                    "UPDATE kbg_nodes SET project_id=?1 WHERE project_id=?2",
                    rusqlite::params![keep_id, mid],
                )?;
                tx.execute(
                    "UPDATE kbg_node_overrides SET project_id=?1 WHERE project_id=?2",
                    rusqlite::params![keep_id, mid],
                )?;
                tx.execute(
                    "UPDATE kbg_timeline_entries SET project_id=?1 WHERE project_id=?2",
                    rusqlite::params![keep_id, mid],
                )?;
            }
            Ok(serde_json::json!({"keep_id": keep_id, "count": merged_ids.len()}))
        })?;
        Ok(())
    }
}
