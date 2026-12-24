//! Observe the production WASAPI, SPC, ING and UND path using only an owned
//! playback process. Timing ends at the actual configured-model IPC receipt.
use super::{ask, paced};
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::{
    AudioCaptureState, AudioInputKind, DesktopAction, DesktopView, TaskControl, TaskReviewChoice,
};
use memoweave_domain::{
    EntityId, MonotonicStamp, OccurrenceTime, RevisionRef, SourceKind, SourceRef,
};
use memoweave_ingestion::EvidenceLocator;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Slot {
    id: String,
    kind: String,
    begin_ms: i64,
    end_ms: i64,
    sound_begin_ms: i64,
    sound_end_ms: i64,
    safe_start_ms: Option<i64>,
    safe_end_ms: Option<i64>,
    expected_date: Option<String>,
}

#[derive(Deserialize)]
struct Plan {
    manifest_sha256: String,
    playback_sha256: String,
    duration_seconds: u64,
    smoke: bool,
    slots: Vec<Slot>,
}

#[derive(Deserialize)]
struct Playback {
    owner_pid: u32,
    play_call_begin_ms: i64,
    play_call_return_ms: i64,
}

#[derive(Deserialize)]
struct CompletedWork {
    source: SourceRef,
    revision: RevisionRef,
    recognized_units: u64,
}

struct Unit {
    from: i64,
    to: i64,
    text: String,
}

struct Recorded {
    proof: CompletedWork,
    from: i64,
    to: i64,
    uncertainty_ms: u64,
    clock: MonotonicStamp,
    observed_at: i64,
    units: Vec<Unit>,
}

#[derive(Default)]
struct ObservedAudio {
    cursor: i64,
    source_count: usize,
    clock_unavailable: usize,
    sources: Vec<Recorded>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl ObservedAudio {
    fn refresh(&mut self, root: &DesktopRoot) {
        // This read-only test observation waits for the serialized sink's
        // real completed STO receipt, after recognition, indexing and UND.
        let page = root.profile().storage().read_view().query(|connection| {
            connection.query_map(
                "SELECT rowid, result_json FROM sto_jobs WHERE rowid > ?1 AND state='succeeded' AND json_extract(spec_json,'$.kind')='wac.audio.process' ORDER BY rowid LIMIT 256",
                [self.cursor],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
        }).unwrap();
        let observed_at = now_ms();
        for (id, raw) in page {
            self.cursor = id;
            self.source_count += 1;
            let proof: CompletedWork = serde_json::from_str(&raw).unwrap();
            let (source, view) = root.imported_source(&proof.source).unwrap();
            assert_eq!(source.kind, SourceKind::SystemAudio);
            assert_eq!(source.revision, proof.revision);
            assert_eq!(view.revision, proof.revision);
            let (OccurrenceTime::Interval { range }, Some(clock)) =
                (source.time.occurred, source.time.monotonic)
            else {
                self.clock_unavailable += 1;
                continue;
            };
            assert_eq!(clock.device_id, source.source.device_id);
            let from = range.start.utc.timestamp_millis();
            let to = range.end.utc.timestamp_millis();
            let units = view
                .units
                .into_iter()
                .filter_map(|unit| {
                    let Some(EvidenceLocator::Audio {
                        start_sample,
                        end_sample,
                        sample_rate,
                        ..
                    }) = unit.audio_range
                    else {
                        return None;
                    };
                    let ms = |sample: u64| {
                        i64::try_from(sample * 1000 / u64::from(sample_rate)).unwrap()
                    };
                    let start = from + ms(start_sample);
                    let end = from + ms(end_sample);
                    (start < end && end <= to + 6).then_some(Unit {
                        from: start,
                        to: end.min(to),
                        text: unit.text,
                    })
                })
                .collect();
            self.sources.push(Recorded {
                proof,
                from,
                to,
                uncertainty_ms: range.start.uncertainty_ms,
                clock,
                observed_at,
                units,
            });
        }
    }
}

fn capture(root: &DesktopRoot) -> AudioCaptureState {
    let DesktopView::AudioCaptureStatus { mut inputs, .. } =
        ask(root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!("capture status not available")
    };
    assert_eq!(inputs.len(), 1);
    let view = inputs.remove(0);
    assert_eq!(view.input, AudioInputKind::Computer);
    view
}

fn select_source<'a>(slot: &Slot, base: i64, sources: &'a [Recorded]) -> Option<&'a Recorded> {
    let speech_begin = base + slot.sound_begin_ms;
    let speech_end = base + slot.sound_end_ms;
    // Only the waveform scheduled between these two verified quiet intervals
    // was authorized for the configured external model.
    let safe_start = base + slot.safe_start_ms.unwrap();
    let safe_end = base + slot.safe_end_ms.unwrap();
    sources.iter().find(|source| {
        source.from >= safe_start
            && source.to <= safe_end
            && source.from <= speech_begin + 400
            && source.to >= speech_end - 300
            && !source.units.is_empty()
            && source.units.len() as u64 == source.proof.recognized_units
    })
}

fn candidate(root: &DesktopRoot, source: &Recorded) -> Value {
    let result = ask(
        root,
        DesktopAction::ProcessWorkSource {
            source: source.proof.source.clone(),
            expected_revision: source.proof.revision.clone(),
            expected_policy: paced::epoch(root),
        },
    );
    let finished = memoweave_capture_audio_windows::pump::clock_anchor(
        source.clock.device_id,
        source.clock.boot_id,
        "Asia/Shanghai".into(),
    )
    .unwrap();
    let source_sample_end = source.units.iter().map(|unit| unit.to).max().unwrap();
    let sample_end_qpc_ms =
        source.clock.elapsed_ms + u64::try_from(source_sample_end - source.from).unwrap();
    let block_end_qpc_ms =
        source.clock.elapsed_ms + u64::try_from(source.to - source.from).unwrap();
    let DesktopView::WorkProcessed {
        receipt,
        candidates,
    } = (match result {
        Ok(view) => view,
        Err(error) => {
            return json!({
                "failure": error.code,
                "recognized_units": source.units.len(),
                "sample_end_to_failure_ms": finished.elapsed_ms.saturating_sub(sample_end_qpc_ms),
            });
        }
    })
    else {
        panic!("unexpected work receipt")
    };
    assert_eq!(
        receipt.model_identity.as_deref(),
        Some("pi-ai/openai_codex/gpt-6.1-sol")
    );
    let grounded = candidates.iter().all(|candidate| {
        source.units.iter().any(|unit| {
            unit.text.contains(&candidate.goal)
                && candidate
                    .due_original
                    .as_ref()
                    .is_none_or(|said| unit.text.contains(said))
        })
    });
    assert!(finished.elapsed_ms >= sample_end_qpc_ms && finished.elapsed_ms >= block_end_qpc_ms);
    json!({
        "candidate_count":candidates.len(),"grounded":grounded,"generator":receipt.model_identity,
        "candidate_ids":candidates.iter().map(|candidate| candidate.id).collect::<Vec<_>>(),
        "candidate_due_quotes":candidates.iter().map(|candidate| &candidate.due_original).collect::<Vec<_>>(),
        "source_sequence":source.proof.source.sequence,"source_revision":source.proof.revision,
        "sample_end_utc_ms":source_sample_end,"clock_uncertainty_ms":source.uncertainty_ms,
        "source_sealed_utc_ms":source.to,"receipt_observed_utc_ms":source.observed_at,
        "sample_end_qpc_ms":sample_end_qpc_ms,"result_qpc_ms":finished.elapsed_ms,
        "sample_end_to_result_ms":finished.elapsed_ms-sample_end_qpc_ms,
        "end_of_block_to_result_ms":finished.elapsed_ms-block_end_qpc_ms,"analysis_ms":receipt.elapsed_ms,
        "recognized_units":source.units.len(),
    })
}

fn prepare_heard_assignment(root: &DesktopRoot, output: &Path, evidence: &Value) -> Value {
    let start = Instant::now();
    let scenario = evidence["id"].as_str().unwrap();
    let (topic, deliverable, required_terms): (&str, &str, &[&str]) = match scenario {
        "work-01" => ("灯塔项目预算表", "预算表模板", &["预算", "王主任"]),
        "work-02" => ("青桥项目验收清单", "验收清单模板", &["验收", "陈经理"]),
        "work-03" => ("会议纪要", "会议纪要框架", &["会议纪要", "项目群"]),
        "work-04" => ("采购对照表", "采购对照表模板", &["采购", "刘经理"]),
        "work-05" => ("青桥项目验收附件", "验收附件清点表", &["验收", "附件"]),
        "work-06" => ("报销凭证核对", "报销凭证核对表", &["报销", "财务"]),
        "work-07" => ("调研报告", "调研报告框架", &["调研", "赵老师"]),
        "work-08" => ("样本清单", "样本清单模板", &["样本", "周经理"]),
        "work-13" => ("北辰项目变更记录", "变更记录模板", &["变更记录", "马会计"]),
        "work-14" => ("质检抽样结果表", "抽样结果表模板", &["抽样", "何主管"]),
        _ => panic!("the single-item preparation fixture must be a declared assignment"),
    };
    if evidence["result"]["candidate_count"] != 1 || evidence["result"]["grounded"] != true {
        return json!({"scenario": scenario, "verified_same_task_draft": false,
            "failure": "one_grounded_candidate_required"});
    }
    let candidate =
        serde_json::from_value::<EntityId>(evidence["result"]["candidate_ids"][0].clone()).unwrap();
    let queue = |root: &DesktopRoot| {
        ask(
            root,
            DesktopAction::GetWorkQueue {
                task_after: None,
                candidate_after: None,
            },
        )
        .unwrap()
    };
    let DesktopView::WorkQueue { tasks, .. } = queue(root) else {
        panic!("work queue")
    };
    assert!(tasks.is_empty());
    let DesktopView::TaskCandidatePreview { token, .. } = ask(
        root,
        DesktopAction::PreviewTaskCandidate {
            candidate,
            decision: TaskReviewChoice::Confirm,
        },
    )
    .unwrap() else {
        panic!("actual candidate preview")
    };
    let DesktopView::TaskCandidateApplied {
        task: Some(task), ..
    } = ask(root, DesktopAction::ApplyTaskCandidate { token }).unwrap()
    else {
        panic!("actual candidate adoption")
    };
    let DesktopView::TaskCandidateApplied {
        task: Some(replayed),
        ..
    } = ask(root, DesktopAction::ApplyTaskCandidate { token }).unwrap()
    else {
        panic!("replayed adoption receipt")
    };
    assert_eq!(replayed, task);
    let task_id = task.entity_id;
    ask(
        root,
        DesktopAction::ControlWorkTask {
            task,
            control: TaskControl::Accept,
            expected_policy: paced::epoch(root),
        },
    )
    .unwrap();
    let DesktopView::WorkTask { task: task_before } =
        ask(root, DesktopAction::GetWorkTask { id: task_id }).unwrap()
    else {
        panic!("confirmed task readback")
    };
    let expected_date = evidence["expected_date"].as_str().unwrap();
    fs::write(
        output.join("heard-task-before-draft.json"),
        serde_json::to_vec_pretty(&task_before).unwrap(),
    )
    .unwrap();
    if task_before.due_display != expected_date {
        return json!({"scenario": scenario, "confirmed_task": task_id,
            "confirmed_task_due_date": task_before.due_display, "verified_same_task_draft": false,
            "failure": "heard_task_due_mismatch"});
    }
    let DesktopView::BuiltinSession { session } =
        ask(root, DesktopAction::OpenBuiltinSession {}).unwrap()
    else {
        panic!("open Pi")
    };
    let id = session.id;
    ask(
        root,
        DesktopAction::SetBuiltinSessionMode {
            session: id,
            expected_revision: session.mode_revision,
            mode: "auto_approve".into(),
        },
    )
    .unwrap();
    let prompt = format!(
        "请先检索并绑定刚接受的唯一待办（{topic}），然后准备一份 Markdown {deliverable}，留作人工核对。把缺少依据的材料和金额列为待补。保留原话日期和实际指定的收件方，另外使用 YYYY-MM-DD 写出当前已核对期限。只新建一份草稿。"
    );
    ask(
        root,
        DesktopAction::SendBuiltinMessage {
            session: id,
            text: prompt,
        },
    )
    .unwrap();
    let settled = loop {
        let DesktopView::BuiltinSession { session } =
            ask(root, DesktopAction::GetBuiltinSession { session: id }).unwrap()
        else {
            panic!("read Pi")
        };
        if !session.busy || start.elapsed() >= Duration::from_secs(165) {
            break session;
        }
        thread::sleep(Duration::from_millis(225));
    };
    fs::write(
        output.join("heard-draft-session.json"),
        serde_json::to_vec_pretty(&settled).unwrap(),
    )
    .unwrap();
    let mut report = json!({"scenario":scenario,"confirmed_task":task_id,"replayed_adoption_same_task":true,
        "actual_configured_model":"pi-ai/openai_codex/gpt-6.1-sol","busy":settled.busy,
        "artifact_count":settled.artifacts.len(),"preparation":settled.preparation,
        "confirmed_task_due_date":task_before.due_display,
        "turn_state":settled.turns.last().map(|turn|&turn.state),
        "turn_failure":settled.turns.last().and_then(|turn|turn.failure_detail.as_ref()),
        "elapsed_ms":start.elapsed().as_millis(),
        "verified_same_task_draft": false});
    if settled.busy {
        let turn = settled.turns.last().unwrap();
        let expected = memoweave_desktop::BuiltinTurnTarget {
            turn: turn.id,
            scope_revision: turn.query_scope.as_ref().unwrap().revision,
        };
        let _ = ask(
            root,
            DesktopAction::CancelBuiltinSession {
                session: id,
                expected: Some(expected),
            },
        );
    } else if let [file] = settled.artifacts.as_slice() {
        let actual = fs::read(root.profile().directory().join("exports").join(&file.name)).unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(&actual)), file.sha256);
        assert_eq!(actual.len() as u64, file.bytes);
        let draft = String::from_utf8(actual).unwrap();
        assert!(file.name.ends_with(".md"));
        let published = file
            .publication
            .as_ref()
            .is_some_and(|receipt| receipt.state == "saved_copy" && !receipt.temporary);
        let same_task = settled
            .preparation
            .as_ref()
            .is_some_and(|plan| plan.task == task_id && plan.verified_formats == ["markdown"]);
        let DesktopView::WorkQueue { tasks, .. } = queue(root) else {
            panic!("work queue after draft")
        };
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, task_id);
        assert_ne!(tasks[0].state, "completed");
        assert_eq!(tasks[0].due_display, expected_date);
        let expected_content =
            required_terms.iter().all(|term| draft.contains(term)) && draft.contains(expected_date);
        report["expected_draft_content"] = json!(expected_content);
        report["verified_same_task_draft"] = json!(
            published
                && same_task
                && expected_content
                && tasks[0].state == "awaiting_acceptance"
                && settled
                    .turns
                    .last()
                    .is_some_and(|turn| turn.state == "completed")
        );
        report["actual_draft_sha256"] = json!(file.sha256);
        report["actual_draft_bytes"] = json!(file.bytes);
        report["current_task_state"] = json!(tasks[0].state);
        fs::write(output.join("actual-heard-draft.md"), draft).unwrap();
    }
    let _ = ask(root, DesktopAction::CloseBuiltinSession { session: id });
    report
}

fn overlap(from: i64, to: i64, window_start: i64, window_end: i64) -> bool {
    from < window_end && to > window_start
}

#[test]
#[ignore = "actual Windows capture of an owned playback session, with production local ASR and configured Codex"]
fn actual_loopback_speech_to_configured_work_candidate() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let path = |key| PathBuf::from(std::env::var_os(key).unwrap());
    let directory = path("MEMOWEAVE_SPC_LOOPBACK_DIR").canonicalize().unwrap();
    assert!(directory.starts_with(workspace.join(".local")));
    let player: u32 = std::env::var("MEMOWEAVE_SPC_LOOPBACK_PLAYER_PID")
        .unwrap()
        .parse()
        .unwrap();
    let plan: Plan =
        serde_json::from_slice(&fs::read(directory.join("plan.json")).unwrap()).unwrap();
    assert_eq!(plan.duration_seconds, if plan.smoke { 60 } else { 3600 });
    assert_eq!(plan.slots.len(), if plan.smoke { 2 } else { 144 });
    let mut journal =
        BufWriter::new(fs::File::create_new(directory.join("results.jsonl")).unwrap());
    let profile = tempfile::tempdir_in(&directory).unwrap();
    let root = DesktopRoot::open(profile.path(), None).unwrap();
    root.configure_import_speech(&workspace, path("MEMOWEAVE_BASE_PYTHON"))
        .unwrap();
    paced::enable_configured_codex(&root, &workspace);
    let option = root.stage_audio_process(player).unwrap();
    ask(
        &root,
        DesktopAction::StartAudioInput {
            selection: option.id,
            expected_policy: paced::epoch(&root),
        },
    )
    .unwrap();
    let ready = Instant::now();
    loop {
        if capture(&root).frames > 0 {
            break;
        }
        assert!(
            ready.elapsed() < Duration::from_secs(12),
            "application loopback never opened"
        );
        thread::sleep(Duration::from_millis(25));
    }
    let started = Instant::now();
    fs::File::create_new(directory.join("play.flag")).unwrap();
    let playback = loop {
        if let Ok(bytes) = fs::read(directory.join("playback-start.json")) {
            break serde_json::from_slice::<Playback>(&bytes).unwrap();
        }
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "player never started"
        );
        thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(playback.owner_pid, player);
    let base = playback.play_call_return_ms;
    let startup_bound = base - playback.play_call_begin_ms;
    assert!((0..=1000).contains(&startup_bound));
    let mut audio = ObservedAudio::default();
    let mut evaluated = vec![];
    for slot in plan
        .slots
        .iter()
        .filter(|slot| slot.kind != "public_speech")
    {
        let result = loop {
            let at = now_ms();
            if at >= base + slot.sound_begin_ms {
                audio.refresh(&root);
                if let Some(source) = select_source(slot, base, &audio.sources) {
                    break candidate(&root, source);
                }
            }
            if at >= base + slot.end_ms + 18_000 {
                let spans = audio
                    .sources
                    .iter()
                    .filter_map(|source| {
                        overlap(
                            source.from,
                            source.to,
                            base + slot.begin_ms,
                            base + slot.end_ms,
                        )
                        .then_some((
                            source.from - base,
                            source.to - base,
                            source.units.len(),
                        ))
                    })
                    .collect::<Vec<_>>();
                let failure = if spans.len() > 1 {
                    "fragmented_or_incomplete"
                } else {
                    "capture_or_transcript_missing"
                };
                break json!({"failure":failure, "intersecting_sources":spans.len(), "relative_source_spans_ms":spans});
            }
            assert!(
                !capture(&root).input_stopped,
                "capture stopped during scheduled input"
            );
            thread::sleep(Duration::from_millis(180));
        };
        let row = json!({"id":slot.id,"kind":slot.kind,"expected_date":slot.expected_date,"result":result});
        writeln!(journal, "{row}").unwrap();
        journal.flush().unwrap();
        println!("LIVE_SPC {row}");
        evaluated.push(row);
    }
    while started.elapsed() < Duration::from_secs(plan.duration_seconds + 1) {
        assert!(
            !capture(&root).input_stopped,
            "capture stopped before workload ended"
        );
        thread::sleep(Duration::from_millis(180));
    }
    loop {
        let cursor = audio.cursor;
        audio.refresh(&root);
        if cursor == audio.cursor {
            break;
        }
    }
    let active = capture(&root);
    ask(
        &root,
        DesktopAction::StopAudioInput {
            input: AudioInputKind::Computer,
        },
    )
    .unwrap();
    let stopped_at = Instant::now();
    let stopped = loop {
        let status = capture(&root);
        if status.input_stopped && !status.cleanup_pending {
            break status;
        }
        assert!(
            stopped_at.elapsed() < Duration::from_secs(12),
            "capture did not stop"
        );
        thread::sleep(Duration::from_millis(25));
    };
    let public = plan
        .slots
        .iter()
        .filter(|slot| slot.kind == "public_speech")
        .collect::<Vec<_>>();
    let public_with_reliable_transcript = public
        .iter()
        .filter(|slot| {
            audio.sources.iter().any(|source| {
                source.units.iter().any(|unit| {
                    overlap(
                        unit.from,
                        unit.to,
                        base + slot.sound_begin_ms,
                        base + slot.sound_end_ms,
                    )
                })
            })
        })
        .count();
    let mut summary = json!({
        "actual_default_windows_root":true,"actual_wasapi_process_loopback":true,"physical_microphone":false,
        "smoke":plan.smoke,"observed_capture_wall_ms":started.elapsed().as_millis(),
        "scope":"Automatic test requests to the explicit existing source-analysis port",
        "manifest_sha256":plan.manifest_sha256,"playback_sha256":plan.playback_sha256,"play_call_wall_ms":startup_bound,
        "audio_capture_status":active,"completed_source_jobs":audio.source_count,"source_clock_unavailable":audio.clock_unavailable,
        "last_capture_sequence":stopped.last_captured_sequence,"native_gap_intervals":stopped.gap_intervals,
        "public_slots":public.len(),"public_slots_with_overlapping_transcript":public_with_reliable_transcript,
        "work_samples":evaluated,
    });
    if std::env::var_os("MEMOWEAVE_SPC_LOOPBACK_DRAFT").is_some() {
        assert!(plan.smoke && evaluated.len() == 1);
        summary["heard_draft"] = prepare_heard_assignment(&root, &directory, &evaluated[0]);
    }
    fs::write(
        directory.join("summary.json"),
        serde_json::to_vec_pretty(&summary).unwrap(),
    )
    .unwrap();
}
