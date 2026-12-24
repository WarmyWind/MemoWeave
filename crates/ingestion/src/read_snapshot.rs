//! Thread-local, operation-owned decoded text. This never replaces source gates.
use super::*;
use std::cell::RefCell;
struct Entry {
    id: RunId,
    owner: usize,
    scope: UseScope,
    view: Arc<RepresentationView>,
    offsets: BTreeMap<usize, Vec<u32>>,
    hits: std::cell::Cell<usize>,
}
thread_local! { static READS:RefCell<Vec<Entry>>=const { RefCell::new(Vec::new()) }; }
pub(super) struct Guard {
    id: RunId,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl EvidenceReadSnapshot for Guard {}
impl Drop for Guard {
    fn drop(&mut self) {
        READS.with(|rows| {
            if std::env::var("MEMOWEAVE_IMPORT_TRACE").as_deref() == Ok("1")
                && let Some(r) = rows.borrow().iter().find(|r| r.id == self.id)
            {
                eprintln!(
                    "source_read_snapshot hits={} units={} offset_tables={}",
                    r.hits.get(),
                    r.view.units.len(),
                    r.offsets.len()
                );
            }
            rows.borrow_mut().retain(|r| r.id != self.id);
        });
    }
}
pub(super) fn pin(
    owner: usize,
    scope: UseScope,
    view: RepresentationView,
) -> Result<Guard, IngestionError> {
    READS.with(|rows| {
        let mut rows = rows.borrow_mut();
        if rows.len() >= 8 {
            return Err(IngestionError::Invalid);
        }
        let id = RunId::new();
        rows.push(Entry {
            id,
            owner,
            scope,
            view: Arc::new(view),
            offsets: BTreeMap::new(),
            hits: std::cell::Cell::new(0),
        });
        Ok(Guard {
            id,
            _thread: std::marker::PhantomData,
        })
    })
}
pub(super) fn text(
    owner: usize,
    reference: &EvidenceRef,
    scope: &UseScope,
) -> Option<Result<String, IngestionError>> {
    let EvidenceLocator::Text {
        unit,
        start_char,
        end_char,
    } = &reference.locator
    else {
        return None;
    };
    READS.with(|rows| {
        let mut rows = rows.borrow_mut();
        let entry = rows.iter_mut().rev().find(|r| {
            r.owner == owner
                && r.scope == *scope
                && r.view.source == reference.source
                && r.view.revision == reference.source_revision
        })?;
        Some((|| {
            reference.validate().map_err(|_| IngestionError::Invalid)?;
            let index = entry
                .view
                .units
                .iter()
                .position(|value| value.unit == *unit)
                .ok_or(IngestionError::Invalid)?;
            let value = &entry.view.units[index].text;
            let offsets = entry.offsets.entry(index).or_insert_with(|| {
                value
                    .char_indices()
                    .map(|(i, _)| i as u32)
                    .chain(std::iter::once(value.len() as u32))
                    .collect()
            });
            let start = *offsets
                .get(*start_char as usize)
                .ok_or(IngestionError::Invalid)? as usize;
            let end = *offsets
                .get(*end_char as usize)
                .ok_or(IngestionError::Invalid)? as usize;
            value
                .get(start..end)
                .map(str::to_owned)
                .ok_or(IngestionError::Invalid)
        })())
    })
}
pub(super) fn get(
    owner: usize,
    reference: &EvidenceRef,
    scope: &UseScope,
) -> Option<Arc<RepresentationView>> {
    READS.with(|rows| {
        rows.borrow()
            .iter()
            .rev()
            .find(|r| {
                r.owner == owner
                    && r.scope == *scope
                    && r.view.source == reference.source
                    && r.view.revision == reference.source_revision
            })
            .map(|r| {
                r.hits.set(r.hits.get() + 1);
                r.view.clone()
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guard_releases_owned_text_and_never_shares_stores_scopes_or_threads() {
        let source = SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let revision = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        let reference = EvidenceRef {
            source: source.clone(),
            source_revision: revision.clone(),
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: 1,
            },
        };
        let make_view = || RepresentationView {
            source: source.clone(),
            revision: revision.clone(),
            units: vec![],
            gaps: vec![],
            audio_layout: None,
            image_layout: None,
            extensions: vec![],
        };
        let guard = pin(17, UseScope::LongTerm, make_view()).unwrap();
        let shared = get(17, &reference, &UseScope::LongTerm).unwrap();
        let weak = Arc::downgrade(&shared);
        drop(shared);
        assert!(get(18, &reference, &UseScope::LongTerm).is_none());
        assert!(
            get(
                17,
                &reference,
                &UseScope::RunOnly {
                    run_id: RunId::new()
                }
            )
            .is_none()
        );
        let other = reference.clone();
        assert!(
            std::thread::spawn(move || get(17, &other, &UseScope::LongTerm).is_none())
                .join()
                .unwrap()
        );
        let nested = (0..7)
            .map(|_| pin(17, UseScope::LongTerm, make_view()).unwrap())
            .collect::<Vec<_>>();
        assert!(pin(17, UseScope::LongTerm, make_view()).is_err());
        drop(nested);
        assert!(weak.upgrade().is_some());
        drop(guard);
        assert!(weak.upgrade().is_none());
        assert!(get(17, &reference, &UseScope::LongTerm).is_none());
    }
}
