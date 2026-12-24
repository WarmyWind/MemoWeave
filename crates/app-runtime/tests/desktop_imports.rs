#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::*;
use memoweave_domain::*;
use std::sync::Arc;
#[path = "cases/default_import_cancel.rs"]
mod cancellation;
#[path = "cases/temporary_import.rs"]
mod temporary;
fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    dispatch(
        root,
        "main",
        "tauri://localhost",
        &IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        },
    )
}
fn revision(root: &DesktopRoot) -> u64 {
    root.profile().policy().cache_stamp().unwrap().epochs.policy
}
#[test]
fn missing_actual_parser_cannot_consume_selection_publish_sources_or_invent_ready_state() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.txt");
    std::fs::write(&input, b"authored staging control").unwrap();
    let root = DesktopRoot::open(&dir.path().join("profile"), None).unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    let selection = root
        .stage_selected_import(SelectedImport::open(&input).unwrap())
        .unwrap();
    assert!(matches!(
        ask(&root, DesktopAction::GetImportStatus {}).unwrap(),
        DesktopView::ImportStatus {
            parser_ready: false,
            temporary_ready: false,
            ..
        }
    ));
    assert!(
        matches!(ask(&root,DesktopAction::AdoptImportFile{id:selection.id,purpose:ImportUse::Background,expected_policy:revision(&root)}),Err(UiError{code,..}) if code=="import_not_ready")
    );
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    ask(&root, DesktopAction::DiscardImportFile { id: selection.id }).unwrap();
    let unsupported = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"adopt_import_file","id":selection.id,"purpose":"background","expected_policy":1,"path":input}});
    assert!(serde_json::from_value::<IpcRequest>(unsupported).is_err());
}
#[test]
#[ignore = "actual pinned local Imports AppContainer and hashed public documents"]
fn actual_default_root_adopts_real_public_documents_with_retention_current_jobs_and_cold_reopen() {
    use memoweave_ingestion::{ImportPurpose, ProcessingState, importers::ImportWorkerClient};
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let start = std::time::Instant::now();
    let client = Arc::new(ImportWorkerClient::open(&workspace, python).unwrap());
    let init_ms = start.elapsed().as_secs_f64() * 1000.0;
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let docs: Vec<_> = inventory["assets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| {
            a["kind"] == "document" && a["relative_path"].as_str().unwrap().ends_with(".md")
        })
        .take(2)
        .collect();
    assert_eq!(docs.len(), 2);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profile");
    let root = DesktopRoot::open_with_import_runtime(&path, None, Some(client.clone())).unwrap();
    let identity = root.profile().identity().clone();
    let mut rows = vec![];
    for (doc, purpose) in docs
        .into_iter()
        .zip([ImportUse::Background, ImportUse::Template])
    {
        let file = SelectedImport::open(
            &workspace
                .join("data/public/raw")
                .join(doc["relative_path"].as_str().unwrap()),
        )
        .unwrap();
        assert_eq!(file.sha256(), doc["sha256"].as_str().unwrap());
        let captured = file.captured_at().clone();
        let selection = root.stage_selected_import(file).unwrap();
        assert!(
            ask(
                &root,
                DesktopAction::AdoptImportFile {
                    id: selection.id,
                    purpose,
                    expected_policy: revision(&root)
                }
            )
            .is_err()
        );
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: revision(&root),
            },
        )
        .unwrap();
        let at = std::time::Instant::now();
        let DesktopView::ImportAdopted { adoption } = ask(
            &root,
            DesktopAction::AdoptImportFile {
                id: selection.id,
                purpose,
                expected_policy: revision(&root),
            },
        )
        .unwrap() else {
            panic!("wrong view")
        };
        let ms = at.elapsed().as_secs_f64() * 1000.0;
        assert!(adoption.units > 0);
        assert_eq!(adoption.state, "memory_pending");
        assert_eq!(adoption.revision.number, 2);
        let (record, view) = root.imported_source(&adoption.source).unwrap();
        assert_eq!(record.processing, ProcessingState::MemoryPending);
        assert_eq!(record.time.captured_at, captured);
        assert!(matches!(
            record.time.occurred,
            OccurrenceTime::Unknown { .. }
        ));
        assert_eq!(
            record.purpose,
            if purpose == ImportUse::Template {
                ImportPurpose::Template
            } else {
                ImportPurpose::Background
            }
        );
        assert_eq!(view.units.len(), adoption.units as usize);
        assert!(root.profile().retention().allows(
            &memoweave_app_runtime::desktop_root::text_retention_key(&adoption.source)
        ));
        assert!(root.profile().retention().allows(
            &memoweave_app_runtime::desktop_root::binary_retention_key(&adoption.source)
        ));
        let grants = root.profile().policy().snapshot().unwrap().grants.len();
        assert!(
            ask(
                &root,
                DesktopAction::AdoptImportFile {
                    id: selection.id,
                    purpose,
                    expected_policy: revision(&root)
                }
            )
            .is_err()
        );
        assert_eq!(
            root.profile().policy().snapshot().unwrap().grants.len(),
            grants
        );
        assert_eq!(root.work_registry().active_count().unwrap(), 0);
        rows.push(serde_json::json!({"source":adoption.source,"units":adoption.units,"elapsed_ms":ms,"parser_ms":adoption.processing_ms,"input_sha256":record.content_sha256}));
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: false,
                expected_policy: revision(&root),
            },
        )
        .unwrap();
        assert!(root.imported_source(&record.source).is_err());
    }
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: revision(&root),
        },
    )
    .unwrap();
    drop(root);
    let cold = DesktopRoot::open(&path, None).unwrap();
    assert_eq!(cold.profile().identity(), &identity);
    for row in &rows {
        let source = serde_json::from_value(row["source"].clone()).unwrap();
        assert!(!cold.imported_source(&source).unwrap().1.units.is_empty());
    }
    assert!(matches!(
        ask(&cold, DesktopAction::GetImportStatus {}).unwrap(),
        DesktopView::ImportStatus {
            parser_ready: false,
            ..
        }
    ));
    let saved = serde_json::json!({"kind":"actual-default-root-public-document-adoption","actual_dpapi":true,"actual_sqlcipher":true,"actual_appcontainer_parser":true,"parser_identity":client.identity(),"client_validation_ms":init_ms,"rows":rows,"understanding_or_memory_adoption_complete":false,"R1_complete":false});
    let output = workspace.join("artifacts/import/desktop-import-adoption.json");
    std::fs::write(output, serde_json::to_vec_pretty(&saved).unwrap()).unwrap();
    println!("DESKTOP_IMPORT_ACTUAL {}", saved);
}

#[test]
#[ignore = "actual native parser, public audio derivative/screenshot and hostile format bytes"]
fn actual_default_import_keeps_media_gaps_explicit_and_retires_failed_format_jobs() {
    use memoweave_ingestion::importers::ImportWorkerClient;
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python).unwrap());
    let fixtures: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("artifacts/import/fixtures.json")).unwrap(),
    )
    .unwrap();
    let mut rows = vec![];
    for id in [
        "docx_chinese",
        "audio_wav",
        "actual_public_screen_png",
        "docx_truncated",
    ] {
        let input = fixtures["samples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == id)
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root =
            DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client.clone())).unwrap();
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: revision(&root),
            },
        )
        .unwrap();
        let file = SelectedImport::open(&workspace.join(input["path"].as_str().unwrap())).unwrap();
        assert_eq!(file.sha256(), input["sha256"].as_str().unwrap());
        let selection = root.stage_selected_import(file).unwrap();
        assert!(matches!(
            ask(&root, DesktopAction::GetImportStatus {}).unwrap(),
            DesktopView::ImportStatus {
                temporary_ready: true,
                ..
            }
        ));
        let start = std::time::Instant::now();
        let result = ask(
            &root,
            DesktopAction::AdoptImportFile {
                id: selection.id,
                purpose: ImportUse::Background,
                expected_policy: revision(&root),
            },
        );
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let job = root
            .profile()
            .storage()
            .read_view()
            .query(|c| c.query_row("SELECT state FROM sto_jobs", [], |r| r.get::<_, String>(0)))
            .unwrap();
        assert_eq!(root.work_registry().active_count().unwrap(), 0);
        if id == "docx_truncated" {
            assert!(result.is_err());
            assert_eq!(job, "failed");
            let number = root
                .profile()
                .storage()
                .read_view()
                .query(|c| {
                    c.query_row("SELECT COUNT(*) FROM ing_revisions", [], |r| {
                        r.get::<_, i64>(0)
                    })
                })
                .unwrap();
            assert_eq!(number, 1);
            rows.push(serde_json::json!({"id":id,"origin":input["origin"],"sha256":input["sha256"],"job":job,"elapsed_ms":ms,"accepted_revision_only":true}));
            continue;
        }
        let DesktopView::ImportAdopted { adoption } = result.unwrap() else {
            panic!("wrong view")
        };
        assert_eq!(job, "succeeded");
        let (source, view) = root.imported_source(&adoption.source).unwrap();
        assert!(matches!(
            source.time.occurred,
            OccurrenceTime::Unknown { .. }
        ));
        assert_eq!(source.revision.number, 2);
        if id == "docx_chinese" {
            assert!(view.units.iter().any(|u| {
                u.text
                    .contains(input["truth"]["paragraph_zero"].as_str().unwrap())
            }));
        } else {
            assert!(adoption.gaps > 0);
            assert_eq!(adoption.state, "partially_parsed");
            assert!(view.units.is_empty());
        }
        rows.push(serde_json::json!({"id":id,"origin":input["origin"],"sha256":input["sha256"],"job":job,"elapsed_ms":ms,"units":adoption.units,"gaps":adoption.gaps,"state":adoption.state,"original_time_unknown":true}));
    }
    let result = serde_json::json!({"kind":"actual-default-import-media-and-format-controls","rows":rows,"ASR_OCR_or_business_quality_complete":false});
    std::fs::write(
        workspace.join("artifacts/import/desktop-import-media-controls.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    println!("DEFAULT_IMPORT_MEDIA {}", result);
}
