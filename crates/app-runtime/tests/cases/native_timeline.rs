//! Native activity port + real UND/EXE event coexistence and stable pagination.
use super::*;
use memoweave_app_runtime::timeline::*;
use std::sync::Mutex;

struct NativeRows(Arc<Mutex<Vec<WorkTimelineItem>>>);
impl NativeTimelineSource for NativeRows {
    fn range(
        &self,
        range: &TimeRange,
        state: &TimelineAuthority,
    ) -> Result<Vec<WorkTimelineItem>, TimelineError> {
        if !state.allowed || state.scope != UseScope::LongTerm {
            return Err(TimelineError::Unavailable);
        }
        Ok(self.0.lock().unwrap().iter().filter(|row|matches!(&row.occurred,OccurrenceTime::Known{at}if at.utc>=range.start.utc&&at.utc<range.end.utc)&&row.known_at.utc<=state.now.utc).cloned().collect())
    }
    fn item(
        &self,
        id: EntityId,
        state: &TimelineAuthority,
    ) -> Result<Option<WorkTimelineItem>, TimelineError> {
        if !state.allowed || state.scope != UseScope::LongTerm {
            return Err(TimelineError::Unavailable);
        }
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .find(|row| row.id == id)
            .cloned())
    }
}
#[test]
fn native_import_actions_and_real_work_events_share_stable_paging_without_inflating_heat() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), false);
    let mut request = s.request.clone();
    request.run = RunId::new();
    request.context.package_id = RunId::new();
    request.context.query_id = RunId::new();
    request.scope.formats = vec![OutputFormat::Markdown];
    request.output_stem = "native-timeline-contract".into();
    s.runtime.prepare(request.clone()).unwrap();
    s.runtime.start(request.run).unwrap();
    let delivered = deliver_preparation(
        &s.runtime,
        &s.artifacts,
        &s.root,
        &s.registrar,
        HandoffPlan {
            run: request.run,
            actions: &[(OutputFormat::Markdown, RunId::new())],
            citation_bindings: &BTreeMap::from([("S1".into(), 0)]),
            task: PreparationTask::Unlinked,
        },
        &|| true,
    )
    .unwrap();
    assert_eq!(delivered.registered.len(), 1);
    let mut present = now();
    present.utc += chrono::Duration::days(1);
    let state = Arc::new(Mutex::new(TimelineAuthority {
        scope: UseScope::LongTerm,
        epochs: s.request.scope.epochs.clone(),
        now: present,
        memory_seq: s.db.memory_seq().unwrap(),
        allowed: true,
    }));
    let row = |index: i64| {
        let mut at = now();
        at.utc += chrono::Duration::seconds(index);
        WorkTimelineItem {
            id: EntityId::new(),
            occurred: OccurrenceTime::Known { at: at.clone() },
            stage: "import_started".into(),
            extent: format!("Explicit native port fixture {index}"),
            known_at: at,
            logical_action: RunId::new(),
        }
    };
    let mut initial = (0..35).map(row).collect::<Vec<_>>();
    // A second representation of one action cannot become a new logical action.
    let mut duplicate = initial[0].clone();
    duplicate.id = EntityId::new();
    initial.push(duplicate);
    let rows = Arc::new(Mutex::new(initial));
    let clock = state.clone();
    let timeline = TimelineService::new(
        s.registrar.services.outcomes.clone(),
        "Asia/Shanghai",
        Arc::new(move || clock.lock().unwrap().clone()),
    )
    .unwrap()
    .with_native_activity(Arc::new(NativeRows(rows.clone())));
    let first = timeline.page("2026-11-13", None).unwrap();
    assert_eq!(first.items.len(), 30);
    let cursor = first.next_cursor.clone().unwrap();
    rows.lock().unwrap().push(row(99));
    assert_eq!(
        timeline
            .changes("2026-11-13", first.snapshot_id)
            .unwrap()
            .new_count,
        1
    );
    let last = timeline.page("2026-11-13", Some(&cursor)).unwrap();
    assert_eq!(last.items.len(), 6);
    assert!(last.next_cursor.is_none());
    let ids = first
        .items
        .iter()
        .chain(last.items.iter())
        .map(|x| x.id)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), 36);
    let actions = first
        .items
        .iter()
        .chain(last.items.iter())
        .map(|x| x.logical_action)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(actions.len(), 36);
    assert!(
        first
            .items
            .iter()
            .chain(last.items.iter())
            .any(|x| x.stage == "saved_copy")
    );
    assert_eq!(
        timeline
            .calendar(2026, Some(11))
            .unwrap()
            .iter()
            .find(|x| x.date == "2026-11-13")
            .unwrap()
            .records,
        37
    );
    let native_id = rows.lock().unwrap()[3].id;
    let (date, location) = timeline.locate(native_id).unwrap();
    assert_eq!(date, "2026-11-13");
    assert!(
        timeline
            .page(&date, Some(&location))
            .unwrap()
            .items
            .iter()
            .any(|x| x.id == native_id)
    );
    let revoked = first
        .items
        .iter()
        .find(|x| x.stage == "import_started")
        .unwrap()
        .id;
    let replacement = rows
        .lock()
        .unwrap()
        .iter()
        .filter(|x| x.id != revoked)
        .cloned()
        .collect();
    *rows.lock().unwrap() = replacement;
    assert!(
        timeline
            .changes("2026-11-13", first.snapshot_id)
            .unwrap()
            .unavailable_ids
            .contains(&revoked)
    );
    state.lock().unwrap().epochs.policy += 1;
    assert!(matches!(
        timeline.page("2026-11-13", Some(&cursor)),
        Err(TimelineError::Expired)
    ));
    state.lock().unwrap().allowed = false;
    assert!(matches!(
        timeline.calendar(2026, Some(11)),
        Err(TimelineError::Unavailable)
    ));
}
