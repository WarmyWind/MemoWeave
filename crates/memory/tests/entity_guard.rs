mod common;
use memoweave_domain::*;
use memoweave_memory::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
#[test]
fn native_catalog_guard_is_rechecked_during_write_and_cas_keeps_previous_name() {
    let temp = tempfile::tempdir().unwrap();
    let (_, _, repo) = common::setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let id = EntityId::new();
    let entity = Entity {
        id,
        kind: EntityKind::Person,
        name: "明确填写的称呼".into(),
        scope_project: None,
        aliases: vec![],
        redirected_to: None,
    };
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    let calls = AtomicUsize::new(0);
    assert!(
        repo.create_entity_guarded(entity.clone(), epochs.clone(), || calls
            .fetch_add(1, Ordering::SeqCst)
            == 0)
            .is_err()
    );
    assert!(calls.load(Ordering::SeqCst) > 1);
    assert!(repo.entity_if_present(id).unwrap().is_none());
    let saved = repo
        .create_entity_guarded(entity, epochs.clone(), || true)
        .unwrap();
    assert!(
        repo.rename_entity_guarded(&saved.revision, "不能写入".into(), epochs.clone(), || false)
            .is_err()
    );
    assert_eq!(repo.entity(id).unwrap().entity.name, "明确填写的称呼");
    let renamed = repo
        .rename_entity_guarded(&saved.revision, "新称呼".into(), epochs.clone(), || true)
        .unwrap();
    assert_eq!(renamed.revision.number, 2);
    assert!(
        repo.rename_entity_guarded(&saved.revision, "旧请求".into(), epochs, || true)
            .is_err()
    );
    assert_eq!(repo.entity(id).unwrap().entity.name, "新称呼");
}
