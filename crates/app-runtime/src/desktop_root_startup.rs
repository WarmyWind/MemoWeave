//! Desktop CLI startup bootstrap and startup failure adapter.
use super::*;

pub struct StartupFailure {
    pub failure: UiError,
}
impl DesktopCore for StartupFailure {
    fn handle(&self, request: &IpcRequest) -> Result<DesktopView, UiError> {
        if matches!(request.action, DesktopAction::GetStatus {}) {
            return Ok(DesktopView::Status {
                status: DesktopStatus {
                    mode: AdapterMode::Local,
                    today: chrono::Utc::now()
                        .with_timezone(&chrono_tz::Asia::Shanghai)
                        .date_naive()
                        .to_string(),
                    timezone: "Asia/Shanghai".into(),
                    core_ready: false,
                    memory_ready: false,
                    global_stopped: false,
                    chat_ready: false,
                    detail: self.failure.message.clone(),
                    sources: vec![],
                    initial_event: None,
                },
            });
        }
        Err(self.failure.clone())
    }
}
pub fn startup(
    args: impl IntoIterator<Item = String>,
    local_data: Option<PathBuf>,
) -> Arc<dyn DesktopCore> {
    // Keep the executable's generic entry small. The service composition and
    // argument branches are compiled once in the library, not per iterator.
    let installation = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    startup_arguments(args.into_iter().collect(), local_data, installation)
}

pub(super) fn startup_arguments(
    args: Vec<String>,
    local_data: Option<PathBuf>,
    installation: Option<PathBuf>,
) -> Arc<dyn DesktopCore> {
    let (desktop, handoff) = start_desktop(args.clone(), local_data.clone(), installation.clone());
    if let Some(handoff) = handoff {
        Arc::new(crate::desktop_migration::MigrationDesktop::new(
            desktop, handoff.directory, handoff.embedding,
            Arc::new(move || start_desktop(args.clone(), local_data.clone(), installation.clone()).0),
            Arc::new(crate::report_output_picker::choose_with_title),
        ))
    } else {
        desktop
    }
}

struct MigrationLaunch {
    directory: PathBuf,
    embedding: Option<(PathBuf, PathBuf)>,
}

pub(crate) fn resolve_installed_native_workers(
    installation: Option<&Path>,
    mut screen_worker: Option<PathBuf>,
    mut window_control_worker: Option<PathBuf>,
) -> (Option<PathBuf>, Option<PathBuf>) {
    if let Some(installation) = installation {
        let native_workers = installation.join("native-workers");
        let installed_screen = native_workers.join("screen-worker.exe");
        let installed_controls = native_workers.join("window-control-worker.exe");
        screen_worker =
            screen_worker.or_else(|| installed_screen.is_file().then_some(installed_screen));
        window_control_worker = window_control_worker
            .or_else(|| installed_controls.is_file().then_some(installed_controls));
    }
    (screen_worker, window_control_worker)
}

pub(crate) fn resolve_installed_pi_runtime(
    installation: Option<&Path>,
    runtimes_dir: &Path,
) -> Option<PathBuf> {
    if let Some(bundled) = installation
        .map(|dir| dir.join("pi-runtime"))
        .filter(|dir| dir.join("node.exe").is_file())
    {
        return Some(bundled);
    }
    let hydrated = runtimes_dir.join("pi-runtime");
    if hydrated.join("node.exe").is_file()
        && crate::runtime_distribution::has_valid_hydrated_marker(&hydrated, "pi-runtime")
    {
        return Some(hydrated);
    }
    None
}

fn start_desktop(
    args: Vec<String>,
    local_data: Option<PathBuf>,
    installation: Option<PathBuf>,
) -> (Arc<dyn DesktopCore>, Option<MigrationLaunch>) {
    let mut migration = None;
    let result = (|| {
        let mut directory = None;
        let mut initial_event = None;
        let mut toast_activation=false;
        let mut com_embedding=false;
        let mut autostart=false;
        let mut runtime_root = None;
        let mut agent_root = None;
        let mut discovery_root = None;
        let mut ocr_root = None;
        let mut screen_worker = None;
        let mut window_control_worker = None;
        let mut speech_root = None;
        let mut work_root = None;
        let mut embedding_root = None;
        let mut pi_root = None;
        let mut pi_node = None;
        let mut base_python = None;
        let mut args = args.into_iter();
        while let Some(argument) = args.next() {
            if argument == "--profile" && directory.is_none() {
                directory =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        error("invalid_arguments", "本机资料位置缺失。")
                    })?));
            } else if argument == "--import-runtime-root" && runtime_root.is_none() {
                runtime_root =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        error("invalid_arguments", "资料解析组件位置缺失。")
                    })?));
            } else if argument == "--pi-runtime-root" && pi_root.is_none() {
                pi_root = Some(PathBuf::from(args.next().ok_or_else(unavailable)?));
            } else if argument == "--pi-node" && pi_node.is_none() {
                pi_node = Some(PathBuf::from(args.next().ok_or_else(unavailable)?));
            } else if argument == "--screen-worker" && screen_worker.is_none() {
                screen_worker =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        error("invalid_arguments", "窗口采集组件位置缺失。")
                    })?));
            } else if argument == "--window-control-worker" && window_control_worker.is_none() {
                window_control_worker=Some(PathBuf::from(args.next().ok_or_else(unavailable)?));
            } else if argument == "--base-python" && base_python.is_none() {
                base_python =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        error("invalid_arguments", "本地运行环境位置缺失。")
                    })?));
            } else if argument == "--agent-discovery-root" && discovery_root.is_none() {
                discovery_root = Some(PathBuf::from(args.next().ok_or_else(unavailable)?));
            } else if argument == "--agent-runtime-root" && agent_root.is_none() {
                agent_root =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        error("invalid_arguments", "Agent 组件位置缺失。")
                    })?));
            } else if argument == "--ocr-runtime-root" && ocr_root.is_none() {
                ocr_root =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        error("invalid_arguments", "图片识别组件位置缺失。")
                    })?));
            } else if argument == "--speech-runtime-root" && speech_root.is_none() {
                speech_root =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        error("invalid_arguments", "语音组件位置缺失。")
                    })?));
            } else if argument == "--understanding-runtime-root" && work_root.is_none() {
                work_root =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        error("invalid_arguments", "工作理解组件位置缺失。")
                    })?));
            } else if argument == "--embedding-runtime-root" && embedding_root.is_none() {
                embedding_root =
                    Some(PathBuf::from(args.next().ok_or_else(|| {
                        error("invalid_arguments", "语义检索组件位置缺失。")
                    })?));
            } else if argument=="--toast-activated" && !toast_activation {
                toast_activation=true;
            } else if argument=="--autostart" && !autostart {
                autostart=true;
            } else if argument=="-Embedding" && !com_embedding {
                com_embedding=true;
            } else if argument.starts_with("memoweave:") && initial_event.is_none() {
                initial_event = Some(parse_deep_link(&argument)?);
            } else {
                return Err(error("invalid_arguments", "无法识别启动参数。"));
            }
        }
        if (com_embedding && !toast_activation) || (toast_activation && directory.is_none()) {
            return Err(error("invalid_arguments", "系统提醒启动参数不完整。"));
        }
        let _ = autostart;
        let explicit_pi = match (pi_root, pi_node) {
            (Some(runtime), Some(node)) => Some((runtime, node)),
            (None, None) => None,
            _ => return Err(error("invalid_arguments", "Pi 组件和本地运行环境需同时指定。")),
        };
        let directory = directory
            .or_else(|| local_data.map(|p| p.join("MemoWeave/profiles/default")))
            .ok_or_else(|| error("profile_path_unavailable", "无法确定本机资料位置。"))?;
        let mut migration_workspace = embedding_root.clone().or_else(|| runtime_root.clone());
        let mut installed_discovery_root = None;
        if let Some(installation) = installation.as_deref()
            && let Some(workers) = installed_worker_runtime::InstalledWorkers::load(installation)
        {
            // Explicit development runtime flags still describe a complete
            // deployment. Never mix their Python environment with this one.
            let uses_explicit_python = [
                &base_python, &runtime_root, &agent_root, &discovery_root, &ocr_root,
                &speech_root, &work_root, &embedding_root,
            ].iter().any(|value| value.is_some());
            if !uses_explicit_python {
                migration_workspace = Some(workers.workspace.clone());
                base_python = Some(workers.base_python);
                runtime_root = Some(workers.workspace.clone());
                ocr_root = Some(workers.workspace.clone());
                speech_root = Some(workers.workspace.clone());
                work_root = Some(workers.workspace.clone());
                installed_discovery_root = Some(workers.workspace.clone());
                embedding_root = Some(workers.workspace);
            }
        }
        (screen_worker, window_control_worker) = resolve_installed_native_workers(
            installation.as_deref(),
            screen_worker,
            window_control_worker,
        );
        migration = Some(MigrationLaunch {
            directory: directory.clone(),
            embedding: migration_workspace.zip(base_python.clone()),
        });
        if (agent_root.is_some()
            || discovery_root.is_some()
            || ocr_root.is_some()
            || speech_root.is_some()
            || work_root.is_some()
            || embedding_root.is_some())
            && base_python.is_none()
        {
            return Err(error(
                "invalid_arguments",
                "Agent 组件与本地运行环境需同时指定。",
            ));
        }
        let client = match (runtime_root, base_python.as_ref()) {
            (None, None) => None,
            (None, Some(_))
                if agent_root.is_some()
                    || discovery_root.is_some()
                    || ocr_root.is_some()
                    || speech_root.is_some()
                    || work_root.is_some()
                    || embedding_root.is_some() =>
            {
                None
            }
            (Some(root), Some(python)) if root.is_absolute() && python.is_absolute() => {
                Some(Arc::new(
                    memoweave_ingestion::importers::ImportWorkerClient::open(&root, python.clone())
                        .map_err(|_| {
                            error(
                                "import_runtime_invalid",
                                "本地资料解析组件未能验证，请检查安装文件。",
                            )
                        })?,
                ))
            }
            _ => {
                return Err(error(
                    "invalid_arguments",
                    "资料解析组件与本地运行环境需同时指定本地绝对位置。",
                ));
            }
        };
        let root = DesktopRoot::open_with_import_runtime(&directory, initial_event, client)?;
        let _ = root.ergonomics_store().reconcile_launch_at_login();
        if let Some(discovery_root) = discovery_root {
            root.configure_agent_discovery(
                &discovery_root,
                base_python.as_ref().ok_or_else(unavailable)?,
            )?;
        } else if let (Some(discovery_root), Some(python)) = (installed_discovery_root, &base_python) {
            // Discovery is optional on existing installations. Keep the
            // workspace open if the installed adapter is absent or damaged.
            let _ = root.configure_agent_discovery(&discovery_root, python);
        }
        if let Some((runtime, node)) = explicit_pi {
            root.configure_pi_connection_runtime(&runtime, &node)?;
        } else if let Some(runtime) = resolve_installed_pi_runtime(
            installation.as_deref(),
            &crate::runtime_distribution::default_runtimes_dir(),
        ) {
            // A missing or damaged install resource leaves the local workspace accessible.
            let _ = root.configure_pi_connection_runtime(&runtime, &runtime.join("node.exe"));
        }
        if let Some(worker) = screen_worker {
            root.configure_screen_capture(&worker)?;
        }
        if let Some(worker)=window_control_worker {root.configure_window_controls(&worker)?;}
        if let Some(agent_root) = agent_root
            && *root.agent_configuration.lock().map_err(|_| unavailable())? == "not_configured"
        {
            root.start_agent_configuration(
                agent_root,
                base_python.clone().ok_or_else(unavailable)?,
            )?;
        }
        if let Some(ocr_root) = ocr_root {
            root.imports
                .start_ocr_configuration(ocr_root, base_python.clone().ok_or_else(unavailable)?)?;
        }
        if let Some(speech_root) = speech_root {
            let python = base_python.clone().ok_or_else(unavailable)?;
            root.speaker_voice.configure(&speech_root, &python);
            root.imports.speech.start(speech_root, python)?;
        }
        if let Some(work_root) = work_root {
            let has_understanding = work_root.join("data/models/understanding/manifest.json").is_file()
                || std::env::var_os("MEMOWEAVE_MODELS_DIR")
                    .map(|dir| PathBuf::from(dir).join("understanding/manifest.json").is_file())
                    .unwrap_or(false)
                || std::env::var_os("LOCALAPPDATA")
                    .map(|dir| PathBuf::from(dir).join("MemoWeave/models/understanding/manifest.json").is_file())
                    .unwrap_or(false);
            if has_understanding {
                root.work
                    .start(work_root, base_python.clone().ok_or_else(unavailable)?)?;
            }
        }
        if let Some(embedding_root) = embedding_root {
            root.semantic
                .start(embedding_root, base_python.ok_or_else(unavailable)?)?;
        }
        root.notice_health.mark_startup_complete();
        Ok(root)
    })();
    let desktop: Arc<dyn DesktopCore> = match result {
        Ok(root) => root,
        Err(failure) => Arc::new(StartupFailure { failure }),
    };
    (desktop, migration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn desktop_root_startup_resolves_bundled_and_slim_hydrated_pi_runtime() {
        let install = tempfile::tempdir().unwrap();
        let runtimes = tempfile::tempdir().unwrap();

        // 1. Neither bundled nor hydrated exists -> None
        assert!(resolve_installed_pi_runtime(Some(install.path()), runtimes.path()).is_none());

        // 2. Slim hydrated pi-runtime WITHOUT .verified.json marker MUST NOT be loaded
        let hydrated_pi = runtimes.path().join("pi-runtime");
        fs::create_dir_all(&hydrated_pi).unwrap();
        fs::write(hydrated_pi.join("node.exe"), b"MZ-node").unwrap();
        assert!(resolve_installed_pi_runtime(Some(install.path()), runtimes.path()).is_none());

        // 3. Slim hydrated pi-runtime WITH valid .verified.json marker loads automatically!
        let marker = serde_json::json!({
            "component_id": "pi-runtime",
            "sha256": "a".repeat(64),
            "extracted_files": 2,
            "extracted_bytes": 1024,
            "hydrated_at_ms": 1700000000000i64
        });
        fs::write(
            hydrated_pi.join(".verified.json"),
            serde_json::to_vec(&marker).unwrap(),
        )
        .unwrap();
        assert_eq!(
            resolve_installed_pi_runtime(Some(install.path()), runtimes.path()),
            Some(hydrated_pi.clone())
        );

        // 4. Bundled pi-runtime in install_dir takes precedence when present with node.exe
        let bundled_pi = install.path().join("pi-runtime");
        fs::create_dir_all(&bundled_pi).unwrap();
        // Empty bundled dir without node.exe still falls back to verified hydrated pi-runtime
        assert_eq!(
            resolve_installed_pi_runtime(Some(install.path()), runtimes.path()),
            Some(hydrated_pi)
        );
        fs::write(bundled_pi.join("node.exe"), b"MZ-bundled-node").unwrap();
        assert_eq!(
            resolve_installed_pi_runtime(Some(install.path()), runtimes.path()),
            Some(bundled_pi)
        );
    }

    #[test]
    fn desktop_root_startup_wires_native_workers_on_fresh_slim_install_without_local_runtime() {
        let install = tempfile::tempdir().unwrap();
        let profile = tempfile::tempdir().unwrap();

        // Simulate fresh Slim installation: schema_version=3 slim descriptor, NO local-runtime hydrated,
        // ONLY bundled native-workers/screen-worker.exe & window-control-worker.exe.
        fs::write(
            install.path().join("local-workers.json"),
            r#"{"schema_version":3,"distribution_mode":"slim"}"#,
        )
        .unwrap();
        let nw = install.path().join("native-workers");
        fs::create_dir_all(&nw).unwrap();
        let screen_exe = nw.join("screen-worker.exe");
        let ctrl_exe = nw.join("window-control-worker.exe");
        fs::write(&screen_exe, b"MZ-screen-worker-stub").unwrap();
        fs::write(&ctrl_exe, b"MZ-window-control-worker-stub").unwrap();

        // Confirm InstalledWorkers::load returns None on unhydrated Slim install (when local-runtime absent)
        // and resolve_installed_native_workers STILL resolves both native workers!
        let (resolved_screen, resolved_ctrl) =
            resolve_installed_native_workers(Some(install.path()), None, None);
        assert_eq!(resolved_screen, Some(screen_exe.clone()));
        assert_eq!(resolved_ctrl, Some(ctrl_exe.clone()));

        // Explicit CLI paths always win over install-dir defaults
        let custom_screen = profile.path().join("custom-screen.exe");
        let (override_screen, override_ctrl) = resolve_installed_native_workers(
            Some(install.path()),
            Some(custom_screen.clone()),
            None,
        );
        assert_eq!(override_screen, Some(custom_screen));
        assert_eq!(override_ctrl, Some(ctrl_exe));

        // End-to-end startup_arguments on fresh Slim install starts cleanly with screen_worker wired!
        let desktop = startup_arguments(
            vec!["--profile".into(), profile.path().to_string_lossy().into_owned()],
            None,
            Some(install.path().to_path_buf()),
        );
        let status = desktop
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetScreenCaptureStatus {},
            })
            .expect("screen capture status must succeed on fresh slim install");
        let DesktopView::ScreenCaptureStatus { worker_ready, .. } = status else {
            panic!("expected ScreenCaptureStatus");
        };
        assert!(
            worker_ready,
            "bundled screen-worker.exe must be wired on fresh Slim install even before local-runtime hydration"
        );
    }
}
