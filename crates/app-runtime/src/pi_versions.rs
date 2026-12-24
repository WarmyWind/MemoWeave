//! A work-use decision over actual current ING candidates, held in RAM only.
//! Unresolved version text is never returned to the model. The bounded wait is
//! shorter than Pi's existing 60-second tool deadline; expiry releases no text.
use memoweave_agent_host::ToolError;
use memoweave_desktop::{BuiltinVersionChoice, BuiltinVersionMember};
use memoweave_domain::*;
use memoweave_ingestion::{
    EvidenceLocator, EvidenceRef, EvidenceResolver, SourceStore,
    document_version_rules::RelationKind, document_versions::VersionSnapshot,
};
use memoweave_policy::UseScope;
use memoweave_retrieval::fulltext::FulltextHit;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(40);
struct Pending {
    view: BuiltinVersionChoice,
    seeds: Vec<SourceRef>,
    epochs: Epochs,
    selected: Option<Vec<SourceRef>>,
    at: Instant,
}

#[cfg(all(test, windows))]
#[path = "pi_versions_tests.rs"]
mod tests;
#[derive(Default)]
struct State {
    pending: Option<Pending>,
    accepted: BTreeMap<String, Vec<SourceRef>>,
    expired: bool,
}
pub(crate) struct PiVersions {
    sources: Arc<SourceStore>,
    state: Mutex<State>,
    stop: Arc<AtomicBool>,
    notice: Mutex<Option<Arc<memoweave_notifications::Producer>>>,
}
fn key(s: &SourceRef) -> String {
    s.idempotency_key()
}
fn groups(snapshot: &VersionSnapshot) -> Vec<Vec<SourceRef>> {
    let mut sets: Vec<BTreeMap<String, SourceRef>> = vec![];
    for edge in &snapshot.relations {
        if edge.kind != RelationKind::PossibleVersion {
            continue;
        }
        let a = key(&edge.left);
        let b = key(&edge.right);
        let mut joined = BTreeMap::from([
            (a.clone(), edge.left.clone()),
            (b.clone(), edge.right.clone()),
        ]);
        let mut i = 0;
        while i < sets.len() {
            if sets[i].contains_key(&a) || sets[i].contains_key(&b) {
                joined.extend(sets.remove(i));
            } else {
                i += 1;
            }
        }
        // A candidate can bridge two previously discovered components.
        sets.push(joined);
    }
    sets.into_iter()
        .map(|s| s.into_values().collect())
        .collect()
}
impl PiVersions {
    pub(crate) fn new(sources: Arc<SourceStore>, stop: Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            sources,
            state: Mutex::new(State::default()),
            stop,
            notice: Mutex::new(None),
        })
    }
    pub(crate) fn observe(&self, notice: Option<Arc<memoweave_notifications::Producer>>) {
        if let Ok(mut current) = self.notice.lock() {
            *current = notice;
        }
    }
    fn notify(&self, state: memoweave_notifications::State) {
        if let Ok(notice) = self.notice.lock()
            && let Some(notice) = notice.as_ref()
        {
            let _ = notice.report(
                state,
                Some(memoweave_notifications::Action::OpenConversation),
            );
        }
    }
    pub(crate) fn clear(&self) {
        if let Ok(mut state) = self.state.lock() {
            *state = State::default();
        }
    }
    fn current(&self, p: &Pending, epochs: &Epochs, live: &dyn Fn() -> bool) -> bool {
        p.epochs == *epochs
            && p.at.elapsed() < WAIT
            && live()
            && self
                .sources
                .document_versions(&p.seeds, live)
                .is_ok_and(|s| s.revision_sha256 == p.view.snapshot_sha256)
    }
    pub(crate) fn pending(
        &self,
        epochs: &Epochs,
        live: &dyn Fn() -> bool,
    ) -> Option<BuiltinVersionChoice> {
        let mut state = self.state.lock().ok()?;
        let p = state.pending.as_ref()?;
        if !self.current(p, epochs, live) {
            state.pending = None;
            state.expired = true;
            self.stop.store(true, Ordering::Release);
            return None;
        }
        if p.selected.is_some() {
            return None;
        }
        Some(p.view.clone())
    }
    pub(crate) fn decide(
        &self,
        ticket: RunId,
        snapshot: &str,
        selected: &[SourceRef],
        separate: bool,
        epochs: &Epochs,
        live: &dyn Fn() -> bool,
    ) -> Result<(), ToolError> {
        let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        let p = state.pending.as_mut().ok_or(ToolError::Stale)?;
        if p.view.ticket != ticket
            || p.view.snapshot_sha256 != snapshot
            || p.selected.is_some()
            || !self.current(p, epochs, live)
        {
            return Err(ToolError::Stale);
        }
        let distinct: BTreeSet<_> = selected.iter().map(key).collect();
        if distinct.len() != selected.len() {
            return Err(ToolError::Invalid);
        }
        let all: Vec<_> = p
            .view
            .groups
            .iter()
            .flatten()
            .map(|m| m.member.source.clone())
            .collect();
        let allowed: BTreeSet<_> = all.iter().map(key).collect();
        if separate {
            if !selected.is_empty() {
                return Err(ToolError::Invalid);
            }
            p.selected = Some(all);
        } else {
            if selected.len() != p.view.groups.len()
                || !distinct.is_subset(&allowed)
                || p.view.groups.iter().any(|g| {
                    g.iter()
                        .filter(|m| distinct.contains(&key(&m.member.source)))
                        .count()
                        != 1
                })
            {
                return Err(ToolError::Invalid);
            }
            p.selected = Some(selected.to_vec());
        }
        Ok(())
    }
    fn quote(
        &self,
        source: &SourceRef,
        expected: &RevisionRef,
        limit: usize,
    ) -> Result<FulltextHit, ToolError> {
        let view = self
            .sources
            .view(source, &UseScope::LongTerm)
            .map_err(|_| ToolError::Denied)?;
        if view.revision != *expected {
            return Err(ToolError::Stale);
        }
        let unit = view
            .units
            .iter()
            .find(|u| !u.text.trim().is_empty())
            .ok_or(ToolError::Unavailable)?;
        let reference = EvidenceRef {
            source: source.clone(),
            source_revision: expected.clone(),
            locator: EvidenceLocator::Text {
                unit: unit.unit.clone(),
                start_char: 0,
                end_char: unit.text.chars().count().min(limit) as u32,
            },
        };
        let resolved = self
            .sources
            .resolve(&reference, &UseScope::LongTerm)
            .map_err(|_| ToolError::Denied)?;
        Ok(FulltextHit {
            document_key: format!("version-use:{}", key(source)),
            reference,
            exact_text: resolved.exact_text.ok_or(ToolError::Unavailable)?,
            project: None,
            rank: 0.,
        })
    }
    #[cfg(test)]
    pub(crate) fn filter(
        &self,
        hits: Vec<FulltextHit>,
        epochs: &Epochs,
        live: &dyn Fn() -> bool,
    ) -> Result<(Vec<FulltextHit>, Option<serde_json::Value>), ToolError> {
        self.filter_scoped(hits, epochs, live, &|_| true)
    }
    pub(crate) fn filter_scoped(
        &self,
        mut hits: Vec<FulltextHit>,
        epochs: &Epochs,
        live: &dyn Fn() -> bool,
        source_allowed: &dyn Fn(&SourceRef) -> bool,
    ) -> Result<(Vec<FulltextHit>, Option<serde_json::Value>), ToolError> {
        if !live() {
            return Err(ToolError::Denied);
        }
        hits.retain(|h| source_allowed(&h.reference.source));
        let mut seeds = BTreeMap::new();
        for hit in &hits {
            let r = self
                .sources
                .current(&hit.reference.source, &UseScope::LongTerm)
                .map_err(|_| ToolError::Denied)?;
            if r.kind == SourceKind::ImportedDocument {
                seeds.insert(key(&r.source), r.source);
            }
        }
        if seeds.is_empty() {
            return Ok((hits, None));
        }
        let seeds: Vec<_> = seeds.into_values().collect();
        let mut snapshot = self
            .sources
            .document_versions(&seeds, live)
            .map_err(|_| ToolError::Denied)?;
        // A family relation is not permission to escape the native question scope.
        // Keep the original full snapshot fingerprint for mutation detection.
        snapshot.members.retain(|m| source_allowed(&m.source));
        snapshot
            .relations
            .retain(|r| source_allowed(&r.left) && source_allowed(&r.right));
        let related = groups(&snapshot);
        if related.is_empty() {
            return Ok((hits, None));
        }
        let members: BTreeMap<_, _> = snapshot
            .members
            .iter()
            .map(|m| (key(&m.source), m))
            .collect();
        let grouped: BTreeSet<_> = related.iter().flatten().map(key).collect();
        // Keep the UI and tool result bounded; do not silently choose a subset.
        if grouped.len() > 16 {
            return Err(ToolError::Unavailable);
        }
        let accepted = self
            .state
            .lock()
            .map_err(|_| ToolError::Unavailable)?
            .accepted
            .get(&snapshot.revision_sha256)
            .cloned();
        let selected = if let Some(selected) = accepted {
            if selected
                .iter()
                .any(|s| !source_allowed(s) || !grouped.contains(&key(s)))
            {
                return Err(ToolError::Stale);
            }
            selected
        } else {
            let mut views = vec![];
            for group in &related {
                let mut out = vec![];
                for source in group {
                    let member = members.get(&key(source)).ok_or(ToolError::Unavailable)?;
                    let quote = self.quote(source, &member.revision, 401)?;
                    out.push(BuiltinVersionMember {
                        member: (*member).clone(),
                        preview: quote.exact_text.chars().take(400).collect(),
                        preview_truncated: quote.exact_text.chars().count() > 400,
                    });
                }
                out.sort_by(|a, b| a.member.name.cmp(&b.member.name));
                views.push(out);
            }
            let ticket = RunId::new();
            {
                let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
                if state.expired {
                    return Err(ToolError::Unavailable);
                }
                state.pending = Some(Pending {
                    view: BuiltinVersionChoice {
                        ticket,
                        snapshot_sha256: snapshot.revision_sha256.clone(),
                        groups: views,
                        complete: snapshot.complete,
                    },
                    seeds: seeds.clone(),
                    epochs: epochs.clone(),
                    selected: None,
                    at: Instant::now(),
                });
            }
            self.notify(memoweave_notifications::State::WaitingInput);
            let mut checked = Instant::now();
            loop {
                if !live() {
                    self.clear();
                    return Err(ToolError::Denied);
                }
                let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
                let Some(p) = state.pending.as_ref() else {
                    return Err(ToolError::Stale);
                };
                if p.view.ticket != ticket
                    || p.at.elapsed() >= WAIT
                    || (checked.elapsed() >= Duration::from_millis(500)
                        && !self.current(p, epochs, live))
                {
                    state.pending = None;
                    state.expired = true;
                    self.stop.store(true, Ordering::Release);
                    return Err(ToolError::Stale);
                }
                if checked.elapsed() >= Duration::from_millis(500) {
                    checked = Instant::now();
                }
                if let Some(selected) = p.selected.clone() {
                    state.pending = None;
                    state
                        .accepted
                        .insert(snapshot.revision_sha256.clone(), selected.clone());
                    self.notify(memoweave_notifications::State::Running);
                    break selected;
                }
                drop(state);
                std::thread::sleep(Duration::from_millis(40));
            }
        };
        if !live()
            || !self
                .sources
                .document_versions(&seeds, live)
                .is_ok_and(|s| s.revision_sha256 == snapshot.revision_sha256)
        {
            return Err(ToolError::Stale);
        }
        let mut output: Vec<_> = hits
            .into_iter()
            .filter(|h| !grouped.contains(&key(&h.reference.source)))
            .collect();
        let per_source = (12000 / selected.len().max(1)).min(2000);
        for source in &selected {
            let m = members.get(&key(source)).ok_or(ToolError::Unavailable)?;
            output.push(self.quote(source, &m.revision, per_source)?);
        }
        // A top-ranked search span can omit the conflicting value. After a
        // choice, resolve an actual bounded source excerpt for every selected
        // version, rather than treating that short search span as its content.
        if !live() {
            return Err(ToolError::Denied);
        }
        Ok((
            output,
            Some(
                serde_json::json!({"selected_sources":selected,"scope":"current_work_only","quote_scope":"bounded opening excerpt, not whole-file coverage","final_adoption_confirmed":false,"compare_separately":selected.len()>related.len(),"note":"Keep selected versions distinct. Use the literal quoted amounts; if the needed information is absent, say it is unavailable. This choice applies to this work only and does not establish historical adoption."}),
            ),
        ))
    }
}
