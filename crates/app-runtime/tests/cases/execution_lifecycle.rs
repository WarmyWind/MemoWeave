//! Actual SQLCipher/ING/EXE/file consumer. Setup's dispatcher and grants are
//! explicit authored contract controls, not a live Codex or production UI.
use super::*;
use memoweave_domain::ports::*;
use memoweave_lifecycle::participants::{DerivedType, ParticipantRegistry};
use std::time::Instant;
#[test]
fn actual_saved_work_exports_through_und_and_lif_without_restoring_native_authority() {
    use memoweave_lifecycle::export::{ExportPlan, import_isolated};
    use memoweave_understanding::{context::*, lifecycle::UnderstandingLifecycle};
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), false);
    let delivery = s
        .deliver(&[
            (OutputFormat::Markdown, RunId::new()),
            (OutputFormat::Docx, RunId::new()),
        ])
        .unwrap();
    assert_eq!(delivery.registered.len(), 2);
    let targets = std::iter::once(s.parent.source.clone())
        .chain(delivery.registered.iter().map(|r| r.source.clone()))
        .collect::<Vec<_>>();
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Export,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: s.request.scope.epochs.clone(),
            allowed_sources: targets.clone(),
            purpose: "actual-saved-work-portable-contract".into(),
        },
        targets,
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let boot = BootId::new();
    let context = Arc::new(ContextTracker::new(
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        Arc::new(move || ContextInstant {
            boot,
            monotonic_ms: 1,
            wall: now(),
        }),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let permission = s.allowed.clone();
    let und = Arc::new(
        UnderstandingLifecycle::new(
            s.registrar.services.episodes.clone(),
            s.registrar.services.outcomes.clone(),
            context,
        )
        .with_authority(Arc::new(move |_| permission.load(Ordering::Acquire))),
    );
    let mut registry = ParticipantRegistry::default();
    registry.register(und.clone()).unwrap();
    registry
        .enable_persistent_type(DerivedType {
            name: "work.episode-and-outcome".into(),
            owner: "UND",
            includes_original_binary: false,
        })
        .unwrap();
    assert_eq!(und.prepare_export(&command).unwrap(), 4);
    let seq = s.db.memory_seq().unwrap();
    let permitted = s.allowed.clone();
    let providers: Vec<Arc<dyn LifecycleParticipant>> = vec![und];
    let plan = ExportPlan::collect(
        command,
        &providers,
        seq,
        vec![],
        now(),
        Arc::new(move |_| permitted.load(Ordering::Acquire)),
    )
    .unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    assert_eq!(plan.manifest().objects.len(), 4);
    let exported = plan.write(temp.path()).unwrap();
    assert!(exported.complete);
    let mut migrations = memoweave_storage::MigrationRegistry::default();
    for m in memoweave_lifecycle::migrations() {
        migrations.register(m).unwrap();
    }
    let isolated = Storage::open(
        temp.path().join("isolated.db"),
        memoweave_storage::DatabaseKey::from_bytes([207; 32]),
        &migrations,
    )
    .unwrap();
    assert_eq!(import_isolated(&exported.directory, &isolated).unwrap(), 4);
    let mut saved = 0;
    for item in &plan.manifest().objects {
        let object: PortableObject = serde_json::from_slice(
            &std::fs::read(exported.directory.join(&item.relative_path)).unwrap(),
        )
        .unwrap();
        assert_eq!(object.body["restored_execution_authority"], false);
        if object.kind == PortableKind::Outcome {
            assert_eq!(object.body["event"]["stage"], "saved_copy");
            assert_eq!(object.body["event"]["contribution"], "agent_assisted");
            assert!(object.body.get("command").is_none());
            saved += 1;
        }
    }
    assert_eq!(saved, 2);
    println!(
        "ROOT_UND_PORTABLE actual_sqlcipher_ing_exe_und_lif=true actual_saved_files=2 portable_objects=4 isolated_objects=4 saved_copy_outcomes=2 read_only_collection=true restored_authority=false controlled_dispatcher=true"
    );
}

#[test]
#[ignore = "isolated debug performance measurement; explicit invocation"]
fn execution_lifecycle_actual_metadata_performance() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), false);
    let started = Instant::now();
    for _ in 0..60 {
        let mut request = s.request.clone();
        request.run = RunId::new();
        s.runtime.prepare(request).unwrap();
    }
    let seed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: s.request.scope.epochs.clone(),
            allowed_sources: vec![s.parent.source.clone()],
            purpose: "authored-execution-perf-contract".into(),
        },
        targets: vec![s.parent.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let permitted = s.allowed.clone();
    let port = ExecutionLifecyclePort::new(
        Arc::new(s.runtime),
        Arc::new(s.artifacts),
        Arc::new(move |_| permitted.load(Ordering::Acquire)),
        memoweave_app_runtime::lifecycle_impact::execution_impact(s.sources),
    );
    let mut samples = Vec::new();
    for _ in 0..30 {
        let at = Instant::now();
        assert_eq!(port.inspect(&command).unwrap().len(), 61);
        samples.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    let at = Instant::now();
    assert!(port.apply(&command).unwrap().complete);
    let cleanup_ms = at.elapsed().as_secs_f64() * 1000.0;
    println!(
        "EXE_LIFECYCLE_PERF {}",
        serde_json::json!({
            "actual_sqlcipher": true, "actual_ing_impact": true,
            "model_called": false, "build": "debug", "seed_runs": 61,
            "seed_additional_runs_ms": seed_ms, "inspect_samples": samples.len(),
            "inspect_p50_ms": samples[14], "inspect_p95_ms": samples[28],
            "inspect_max_ms": samples[29], "cleanup_single_ms": cleanup_ms,
        })
    );
}

#[test]
fn deleting_original_retires_transitive_runs_cleans_ledgers_and_keeps_independent_files() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), false);
    let delivered = s
        .deliver(&[
            (OutputFormat::Markdown, RunId::new()),
            (OutputFormat::Docx, RunId::new()),
        ])
        .unwrap();
    assert_eq!(delivered.registered.len(), 2);
    let derived = &delivered.registered[0];
    let view = s
        .sources
        .view(&derived.source, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(view.extensions[0].dependencies, vec![s.parent.clone()]);
    let unit = &view.units[0];
    let reference = EvidenceRef {
        source: derived.source.clone(),
        source_revision: derived.source_revision.clone(),
        locator: EvidenceLocator::Text {
            unit: unit.unit.clone(),
            start_char: 0,
            end_char: unit.text.chars().count() as u32,
        },
    };
    assert!(s.sources.resolve(&reference, &UseScope::LongTerm).is_ok());
    let mut second = s.request.clone();
    second.run = RunId::new();
    second.context.package_id = RunId::new();
    second.context.evidence = vec![SelectedEvidence {
        reference,
        exact_text: Some(unit.text.clone()),
        canonical_group: "actual-derived-artifact".into(),
        uncertainty: None,
    }];
    s.runtime.prepare(second.clone()).unwrap();
    let mut independent = s.request.clone();
    independent.run = RunId::new();
    independent.context.evidence.clear();
    s.runtime.prepare(independent.clone()).unwrap();
    let Setup {
        db,
        sources,
        runtime,
        artifacts,
        request,
        parent,
        allowed,
        ..
    } = s;
    let runtime = Arc::new(runtime);
    let permitted = allowed.clone();
    let target = parent.source.clone();
    let expected_epochs = request.scope.epochs.clone();
    let expected_grant = GrantId::new();
    let check_target = target.clone();
    let port = Arc::new(ExecutionLifecyclePort::new(
        runtime.clone(),
        Arc::new(artifacts),
        Arc::new(move |c| {
            permitted.load(Ordering::Acquire)
                && c.scope.grant_id == expected_grant
                && c.scope.epochs == expected_epochs
                && c.targets == [check_target.clone()]
        }),
        memoweave_app_runtime::lifecycle_impact::execution_impact(sources.clone()),
    ));
    let mut registry = ParticipantRegistry::default();
    registry.register(port.clone()).unwrap();
    registry
        .enable_persistent_type(DerivedType {
            name: "execution.metadata".into(),
            owner: "EXE",
            includes_original_binary: false,
        })
        .unwrap();
    registry.require_persistent("execution.metadata").unwrap();
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: expected_grant,
            epochs: request.scope.epochs.clone(),
            allowed_sources: vec![target.clone()],
            purpose: "actual-root-execution-lifecycle-contract".into(),
        },
        targets: vec![target],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let dependencies = port.inspect(&command).unwrap();
    assert_eq!(dependencies.len(), 2);
    assert!(
        dependencies
            .iter()
            .any(|d| d.object_id.as_uuid() == second.run.as_uuid())
    );
    let before: Vec<_> = delivered
        .verified_files
        .iter()
        .map(|file| {
            let path = temp.path().join("output").join(&file.leaf_name);
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(format!("{:x}", Sha256::digest(&bytes)), file.sha256);
            (path, bytes)
        })
        .collect();
    assert!(port.apply(&command).unwrap().complete);
    assert!(port.apply(&command).unwrap().complete);
    assert!(runtime.collect(request.run).is_err());
    assert!(runtime.prepare(second).is_err());
    assert_eq!(
        runtime.inspect(independent.run).unwrap().status,
        RunStatus::Prepared
    );
    let counts = db
        .read_view()
        .query(|c| {
            Ok((
                c.query_row("SELECT count(*) FROM exe_runs", [], |r| r.get::<_, u32>(0))?,
                c.query_row("SELECT count(*) FROM exe_artifacts", [], |r| {
                    r.get::<_, u32>(0)
                })?,
                c.query_row("SELECT count(*) FROM exe_retired_runs", [], |r| {
                    r.get::<_, u32>(0)
                })?,
            ))
        })
        .unwrap();
    assert_eq!(counts, (1, 0, 2));
    // Source cleanup belongs to ING, not to EXE's module writer.
    sources
        .set_lifecycle(&parent.source, SourceLifecycle::Deleted)
        .unwrap();
    for item in &delivered.registered {
        assert!(sources.view(&item.source, &UseScope::LongTerm).is_err());
        assert!(
            sources
                .raw_bytes(&item.source, &UseScope::LongTerm)
                .is_err()
        );
    }
    for (path, bytes) in before {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    let mut export = command;
    export.action = LifecycleAction::Export;
    assert!(port.export(&export, None, 128).unwrap().objects.is_empty());
    allowed.store(false, Ordering::Release);
    assert!(port.inspect(&export).is_err());
    assert!(port.export(&export, None, 128).is_err());
    println!(
        "ROOT_EXE_LIFECYCLE actual_sqlcipher_ing_exe_files=true affected_runs=2 independent_runs=1 removed_save_ledgers=2 independent_user_files_unchanged=2 model_called=false"
    );
}

#[test]
#[ignore = "uses an owned live Codex thread and one explicit public-model request"]
fn local_cleanup_does_not_claim_the_same_live_codex_session_was_erased() {
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    };

    struct OwnedDriver {
        process: Child,
        input: ChildStdin,
        output: BufReader<ChildStdout>,
    }
    impl OwnedDriver {
        fn receipt(&mut self) -> serde_json::Value {
            let mut line = String::new();
            assert!(
                self.output.read_line(&mut line).unwrap() > 0,
                "owned Codex driver closed"
            );
            serde_json::from_str(&line).unwrap()
        }

        fn request(&mut self, action: &str) -> serde_json::Value {
            writeln!(self.input, "{action}").unwrap();
            self.input.flush().unwrap();
            self.receipt()
        }
    }
    impl Drop for OwnedDriver {
        fn drop(&mut self) {
            if self.process.try_wait().is_ok_and(|exit| exit.is_none()) {
                let _ = self.process.kill();
                let _ = self.process.wait();
            }
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let workspace = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let python = std::env::var_os("MEMOWEAVE_BASE_PYTHON")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| workspace.join(".venv/Scripts/python.exe"));
    let directory = temp.path().join("external-session");
    std::fs::create_dir(&directory).unwrap();
    let mut process = Command::new(python)
        .arg("-X")
        .arg("utf8")
        .arg(workspace.join("evals/modules/EXE/live_session_retention.py"))
        .arg(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let input = process.stdin.take().unwrap();
    let output = BufReader::new(process.stdout.take().unwrap());
    let mut driver = OwnedDriver {
        process,
        input,
        output,
    };
    let hello = driver.receipt();
    let backend: BackendDescriptor = serde_json::from_value(hello["backend"].clone()).unwrap();
    backend.validate().unwrap();
    assert_eq!(backend.model, "gpt-6.1-sol");
    let remote_thread = hello["thread_sha256"].clone();
    let driver = Arc::new(std::sync::Mutex::new(driver));
    let dispatch_driver = driver.clone();
    let expected_thread = remote_thread.clone();
    let backend_id = backend.backend_id.clone();
    let marker = "MEMOWEAVE-EXE005-PUBLIC-BOUNDARY";
    let Setup {
        db,
        sources,
        runtime: fixture_runtime,
        artifacts,
        root,
        mut request,
        parent,
        ..
    } = Setup::new(temp.path(), false);
    drop(fixture_runtime);
    request.run = RunId::new();
    request.context.package_id = RunId::new();
    request.backend_id = backend_id;
    let runtime = Arc::new(
        ExecutionRuntime::new(
            BackendProbe {
                schema_version: 1,
                status: ProbeStatus::Ready,
                backend: Some(backend),
                gap_codes: vec![],
                fixture_artifact_sha256: Some(format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&hello).unwrap())
                )),
            },
            db.module_writer("EXE").unwrap(),
            db.read_view(),
            Arc::new(|_, _| true),
            Arc::new(|_, _| true),
            Arc::new(now),
            Arc::new(move |call, _, _, active| {
                assert!(active());
                let reply = dispatch_driver.lock().unwrap().request("dispatch");
                assert_eq!(reply["thread_sha256"], expected_thread);
                assert_eq!(reply["answer"], marker);
                assert_eq!(reply["turn_completed"], true);
                DispatchOutcome::Draft(BackendDraft {
                    input_package: call.context.package_id,
                    uncertainty: vec![],
                    ast: ReportAst {
                        schema_version: 1,
                        title: "External session boundary evaluation".into(),
                        blocks: vec![ReportBlock::Paragraph {
                            text: reply["answer"].as_str().unwrap().into(),
                            sources: vec![],
                        }],
                        source_index: vec![],
                    },
                })
            }),
            Arc::new(|_| {}),
        )
        .unwrap(),
    );
    runtime.prepare(request.clone()).unwrap();
    let started = Instant::now();
    runtime.start(request.run).unwrap();
    let model_ms = started.elapsed().as_millis();
    let draft = runtime.collect(request.run).unwrap();
    assert!(
        matches!(draft.ast.blocks.as_slice(), [ReportBlock::Paragraph {text, ..}] if text == marker)
    );
    let expected = memoweave_reporting::render_markdown(&draft.ast).unwrap();
    let artifact = runtime
        .save_artifact(
            request.run,
            RunId::new(),
            OutputFormat::Markdown,
            &artifacts,
            &root,
        )
        .unwrap();
    let output_file = temp
        .path()
        .join("output")
        .join(&artifact.receipt().leaf_name);
    let before = std::fs::read(&output_file).unwrap();
    assert_eq!(before, expected.bytes);
    let allowed = parent.source.clone();
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: request.scope.epochs,
            allowed_sources: vec![allowed.clone()],
            purpose: "authorized-owned-external-session-evaluation".into(),
        },
        targets: vec![allowed],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let exact_operation = command.operation_id;
    let port = ExecutionLifecyclePort::new(
        runtime.clone(),
        Arc::new(artifacts),
        Arc::new(move |c| c.operation_id == exact_operation),
        memoweave_app_runtime::lifecycle_impact::execution_impact(sources.clone()),
    );
    assert!(
        port.inspect(&command)
            .unwrap()
            .iter()
            .any(|item| item.object_id.as_uuid() == request.run.as_uuid())
    );
    let receipt = port.apply(&command).unwrap();
    assert_eq!(
        (
            receipt.module_id.as_str(),
            receipt.complete,
            receipt.remaining
        ),
        ("EXE", true, 0)
    );
    sources
        .set_lifecycle(&parent.source, SourceLifecycle::Deleted)
        .unwrap();
    assert!(runtime.inspect(request.run).is_err());
    let cold = ExecutionRuntime::open_metadata(
        db.module_writer("EXE").unwrap(),
        db.read_view(),
        Arc::new(now),
        Arc::new(|_| {}),
    )
    .unwrap();
    assert!(cold.inspect(request.run).is_err());
    assert_eq!(std::fs::read(output_file).unwrap(), before);
    let remote = driver.lock().unwrap().request("check_after_delete");
    assert_eq!(remote["thread_sha256"], remote_thread);
    assert_eq!(remote["read"], true);
    assert_eq!(remote["loaded"], true);
    assert_eq!(remote["ephemeral"], true);
    assert_eq!(remote["external_writes_requested"], 0);
    assert!(driver.lock().unwrap().process.wait().unwrap().success());
    println!(
        "EXE_EXTERNAL_BOUNDARY actual_model=gpt-6.1-sol model_ms={model_ms} same_loaded_ephemeral_thread_after_delete=true managed_exe_complete=true managed_remaining=0 cold_old_run_available=false unchanged_independent_output=1 external_erase_requested=false"
    );
}
