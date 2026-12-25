//! Actual WGC bytes -> ING, job-bound local OCR, ordinary pixel expiry and RET.
use crate::{
    desktop_capture_admission::CaptureAdmission,
    desktop_import_index::ImportIndexPort,
    profile::LocalProfile,
    work_registry::{RootWorkRegistry, WorkGate},
};
use memoweave_capture_audio_windows::ingest::ClockAnchor;
use memoweave_capture_screen_windows::{keyframes::*, text_parser::*, worker_client::WindowImage};
use memoweave_desktop::{UiError, error};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_job_runtime::*;
use memoweave_lifecycle::retention::*;
use memoweave_model_gateway::*;
use memoweave_policy::*;
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};
fn failed() -> UiError {
    error(
        "screen_processing_unavailable",
        "窗口文字尚未整理完成，请核对来源状态。",
    )
}
#[derive(Default)]
pub(crate) struct ScreenProgress {
    pub frames: AtomicU64,
    pub stored: AtomicU64,
    pub parsed: AtomicU64,
    pub failures: AtomicU64,
    pub last_source: Mutex<Option<SourceRef>>,
    pub state: Mutex<&'static str>,
}
pub(crate) struct ScreenSink {
    pub profile: Arc<LocalProfile>,
    pub sources: Arc<SourceStore>,
    pub works: Arc<RootWorkRegistry>,
    pub admission: Arc<CaptureAdmission>,
    pub observations: Arc<crate::desktop_observations::NativeObservations>,
    pub index: ImportIndexPort,
    pub jobs: Arc<JobRuntime>,
    pub ocr: Arc<LocalProvider>,
    pub progress: Arc<ScreenProgress>,
    pub perception: Option<Arc<crate::perception_policy::PerceptionStore>>,
    pub llm: Option<Arc<crate::desktop_llm::DesktopLlm>>,
    pub coalescer: Option<Arc<crate::perception_coalescer::PerceptionCoalescer>>,
    pub last_text: Arc<Mutex<String>>,
    pub last_vlm_at: Arc<Mutex<Option<Instant>>>,
    pub vlm_cancel: Arc<std::sync::atomic::AtomicBool>,
}
pub(crate) struct ScreenIdentity {
    pub stream: StreamId,
    pub clock: ClockAnchor,
    pub resource: Resource,
    pub epochs: Epochs,
    pub label: String,
    pub auto_context: Option<crate::perception_coalescer::AutoCaptureContext>,
}
impl ScreenSink {
    pub fn process(
        &self,
        identity: &ScreenIdentity,
        sequence: u64,
        image: &WindowImage,
        authority: WorkGate,
        visual_delta: bool,
    ) -> Result<SourceRef, UiError> {
        let (captured, elapsed) = identity
            .clock
            .time_at(u64::try_from(image.frame_time_100ns).map_err(|_| failed())?)
            .map_err(|_| failed())?;
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let record = SourceRecord {
            schema_version: 1,
            source: SourceRef {
                device_id: identity.clock.device_id,
                stream_id: identity.stream,
                sequence,
            },
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: SourceKind::Screen,
            resource: identity.resource.clone(),
            display_name: format!("{} · 可见窗口", identity.label),
            mime_type: "image/png".into(),
            content_sha256: format!("{:x}", Sha256::digest(&*image.png)),
            content_bytes: image.png.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known {
                    at: captured.clone(),
                },
                captured_at: captured,
                received_at: crate::desktop_root::now(),
                recorded_at: crate::desktop_root::now(),
                valid: None,
                monotonic: Some(MonotonicStamp {
                    device_id: identity.clock.device_id,
                    boot_id: identity.clock.boot_id,
                    elapsed_ms: elapsed,
                }),
            },
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: pending.clone(),
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: identity.epochs.clone(),
        };
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        let profile = self.profile.clone();
        let current = stamp.clone();
        let base: WorkGate = Arc::new(move || {
            authority()
                && profile.policy().cache_is_current(&current)
                && profile.memory_allowed(Stage::Persist)
                && profile.memory_allowed(Stage::QueryDisplay)
        });
        self.works.execute(UseScope::LongTerm,base.clone(),|work|{
            let admitted=work.clone();self.admission.with_record(&record,Arc::new(move||admitted.is_live()),||{
                let capacity = self.profile.reserve_capture_storage(record.content_bytes)?;
                if !base() || !work.is_live() { return Err(failed()); }
                let anchor=record.time.captured_at.utc.timestamp_millis();
                self.profile.retention().register_batch(vec![RetentionRegistration{key:crate::desktop_root::text_retention_key(&record.source),owner:"ING".into(),class:RetentionClass::WorkText,anchor_ms:anchor,explicit_until_ms:None,sources:vec![record.source.clone()],derived_keys:vec![]},RetentionRegistration{key:crate::desktop_root::binary_retention_key(&record.source),owner:"ING".into(),class:RetentionClass::OrdinaryFrame,anchor_ms:anchor,explicit_until_ms:None,sources:vec![record.source.clone()],derived_keys:vec![]}],stamp.epochs.clone()).map_err(|_|failed())?;
                let source=self.sources.accept(record.clone(),&image.png).map_err(|_|failed())?;
                drop(capacity);
                self.progress.stored.fetch_add(1,Ordering::Relaxed);
                *self.progress.last_source.lock().map_err(|_|failed())?=Some(source.source.clone());
                let plan=schedule_frame_retention(&self.sources,&source,anchor,FrameRetention::Ordinary,|r,_|base()&&work.is_live()&&r.source==source.source).map_err(|_|failed())?;
                let start=Instant::now();let wall=chrono::Utc::now().timestamp_millis();let clock:Arc<dyn Fn()->i64+Send+Sync>=Arc::new(move||wall.saturating_add(start.elapsed().as_millis().min(i64::MAX as u128) as i64));
                let spec=JobSpec{schema_version:1,kind:"scr.visible.process".into(),source:source.source.clone(),input_revision:source.revision.clone(),epochs:stamp.epochs.clone(),model_identity:self.ocr.model_identity().into(),scope_fingerprint:format!("{:x}",Sha256::digest(serde_json::to_vec(&serde_json::json!(["native-screen",identity.stream,sequence,stamp.epochs])).map_err(|_|failed())?)),input_hash:source.content_sha256.clone(),max_retries:0,retry_mode:RetryMode::Never};
                let id=self.jobs.enqueue(spec.clone(),Priority::Background,clock()).map_err(|_|failed())?;
                let exact=serde_json::to_value(&spec).map_err(|_|failed())?;
                let lease=self.jobs.claim_job(id,clock(),|s|base()&&serde_json::to_value(s).is_ok_and(|v|v==exact)).map_err(|_|failed())?.ok_or_else(failed)?;
                if lease.job_id!=id{let _=self.jobs.cancel(lease.job_id);return Err(failed())}
                struct Release<'a>(&'a JobRuntime,Lease,bool);impl Drop for Release<'_>{fn drop(&mut self){if !self.2{let _=self.0.cancel(self.1.job_id);let _=self.0.acknowledge_cancel(&self.1);}}}
                let mut release=Release(&self.jobs,lease.clone(),false);
                let jobs=self.jobs.clone();let proof=lease.clone();let now=clock.clone();let parent=base.clone();let owned=work.clone();
                let live:WorkGate=Arc::new(move||owned.is_live()&&parent()&&jobs.permits(&proof,now(),|s|s.kind=="scr.visible.process"&&s.epochs==proof.spec.epochs&&s.input_hash==proof.spec.input_hash).unwrap_or(false));
                let job=JobId::new();let permit=ModelJobPermit{job,epochs:stamp.epochs.clone(),use_scope:UseScope::LongTerm,inputs:vec![BoundModelInput{source:source.source.clone(),revision:source.revision.clone()}]};
                let exact=serde_json::to_vec(&permit).map_err(|_|failed())?;let input=source.clone();let sources=self.sources.clone();let local_live=live.clone();
                let bound=JobBoundLocalProvider::new(self.ocr.clone(),permit,work.cancellation_signal(),Arc::new(move|p|serde_json::to_vec(p).is_ok_and(|s|s==exact)&&local_live()&&sources.current(&input.source,&input.use_scope).is_ok_and(|s|s.revision==input.revision&&s.content_sha256==input.content_sha256&&s.availability.image==Availability::Available))).map_err(|_|failed())?;
                let expected=source.clone();let exact_window=image.window.clone();let commit_live=live.clone();
                let commit:ScreenCommitGate=Arc::new(move|op,r,w|op==job&&*w==exact_window&&r.source==expected.source&&r.revision.entity_id==expected.revision.entity_id&&(r.revision==expected.revision||r.revision.number==expected.revision.number+1)&&r.resource==expected.resource&&r.kind==expected.kind&&r.time==expected.time&&r.content_bytes==expected.content_bytes&&r.content_sha256==expected.content_sha256&&r.epochs==expected.epochs&&r.use_scope==expected.use_scope&&commit_live());
                let document=VisibleTextParser::new(Arc::new(bound)).map_err(|_|failed())?.parse(&source,&image.png,ParseFrame{operation_id:job,window:image.window.clone(),viewport:image.viewport,region:None,regions:vec![],display_scale:None,document_zoom:None},vec![],&commit).map_err(|_|failed())?;
                let parsed=publish_text(&self.sources,&source,&document,&commit).map_err(|_|failed())?;
                // Pixel expiry does not change text revision. It has its own
                // owner cleanup ledger; expired images cannot be reopened.
                finish_frame_parse(&self.sources,&parsed,&plan,chrono::Utc::now().timestamp_millis(),|r,p|r.source==source.source&&p.source_revision==source.revision&&live()).map_err(|_|failed())?;
                let current=self.sources.current(&parsed.source,&parsed.use_scope).map_err(|_|failed())?;
                let view=self.sources.view(&current.source,&current.use_scope).map_err(|_|failed())?;
                let indexed=self.index.authority.index(&self.index.index,&current,&view,stamp.epochs.clone(),live.clone()).map_err(|_|failed())?;
    let observed=self.observations.observe(&current,&view,stamp.epochs.clone(),live.clone())?;
                self.record_post_capture(identity, &current, &document, &image.png, anchor, visual_delta);
                self.jobs.complete(&lease,serde_json::json!({"observations":observed,"source":current.source,"revision":current.revision,"blocks":document.blocks.len(),"gaps":document.gaps,"indexed":indexed,"processing_ms":start.elapsed().as_millis()}),clock(),|_|base()&&work.is_live()).map_err(|_|failed())?;release.2=true;
                self.progress.parsed.fetch_add(1,Ordering::Relaxed);
                Ok(current.source)
            })
        }).map_err(|_|failed())?
    }

    fn record_post_capture(
        &self,
        identity: &ScreenIdentity,
        current: &SourceRecord,
        document: &memoweave_capture_screen_windows::text_diff::ScreenTextDocument,
        png_bytes: &[u8],
        anchor_ms: i64,
        visual_delta: bool,
    ) {
        let Some(coalescer) = &self.coalescer else {
            return;
        };
        let (proc_name, win_title, capture_text, capture_images, auto_project) =
            if let Some(ctx) = &identity.auto_context {
                (
                    ctx.process_name.as_str(),
                    ctx.window_title.as_str(),
                    ctx.capture_text,
                    ctx.capture_images,
                    ctx.auto_project_id.as_deref(),
                )
            } else {
                ("", identity.label.as_str(), true, true, None)
            };
        if let Some(p) = &self.perception
            && crate::perception_policy::is_window_denied(&p.policy(), proc_name, win_title)
        {
            return;
        }
        let full_text = if capture_text {
            let joined = document
                .blocks
                .iter()
                .map(|b| b.text.trim())
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            memoweave_capture_screen_windows::visual_utils::clean_ocr_caption_lines(
                &joined,
                Some(win_title),
            )
        } else {
            String::new()
        };
        let text_dup = if let Ok(mut prev) = self.last_text.lock() {
            let sim = memoweave_capture_screen_windows::visual_utils::normalized_text_similarity(
                &prev, &full_text,
            );
            let is_dup = !prev.is_empty() && sim >= 0.92 && !visual_delta;
            if !full_text.is_empty() && !is_dup {
                *prev = full_text.clone();
            }
            is_dup
        } else {
            false
        };
        if text_dup && (!capture_images || !visual_delta) {
            return;
        }
        let work_ctx =
            memoweave_capture_screen_windows::episode::normalize_work_context(proc_name, win_title);
        let save_text = if text_dup { "" } else { &full_text };
        let Some(event_id) = coalescer.record_screen_frame_with_context(
            &work_ctx.canonical_key,
            &identity.label,
            win_title,
            save_text,
            auto_project,
            Some(current.source.clone()),
            anchor_ms,
            capture_images && visual_delta,
            Some(&work_ctx),
        ) else {
            return;
        };
        if !capture_images || !visual_delta {
            return;
        }
        let Some(perception) = &self.perception else {
            return;
        };
        let Ok(rel) = perception.save_keyframe_png(event_id, png_bytes) else {
            return;
        };
        let policy = perception.policy();
        let vision_ok = policy.image_vision_enabled
            && self.llm.as_ref().is_some_and(|l| l.vision_ready());
        let now_ms = chrono::Utc::now().timestamp_millis();
        if !vision_ok {
            let _ = perception.upsert_event_visual(&crate::perception_policy::EventVisualRecord {
                event_id: event_id.to_string(),
                keyframe_rel: Some(rel),
                visual_summary: None,
                visual_model: None,
                visual_status: "skipped_no_vision".into(),
                window_label: Some(identity.label.clone()),
                updated_ms: now_ms,
            });
            return;
        }
        let throttled = self.last_vlm_at.lock().is_ok_and(|mut slot| {
            let due = slot.is_none_or(|t| {
                t.elapsed().as_secs() >= crate::perception_policy::VLM_THROTTLE_SECS
            });
            if due {
                *slot = Some(Instant::now());
            }
            !due
        });
        if throttled {
            let _ = perception.upsert_event_visual(&crate::perception_policy::EventVisualRecord {
                event_id: event_id.to_string(),
                keyframe_rel: Some(rel),
                visual_summary: None,
                visual_model: None,
                visual_status: "none".into(),
                window_label: Some(identity.label.clone()),
                updated_ms: now_ms,
            });
            return;
        }
        if !self.admission.processing_allowed() || self.vlm_cancel.load(Ordering::Acquire) {
            return;
        }
        let _ = perception.upsert_event_visual(&crate::perception_policy::EventVisualRecord {
            event_id: event_id.to_string(),
            keyframe_rel: Some(rel.clone()),
            visual_summary: None,
            visual_model: None,
            visual_status: "pending".into(),
            window_label: Some(identity.label.clone()),
            updated_ms: now_ms,
        });
        if let Some(llm) = self.llm.clone() {
            let works = self.works.clone();
            let admission = self.admission.clone();
            let profile = self.profile.clone();
            let perception = perception.clone();
            let coalescer = coalescer.clone();
            let cancel = self.vlm_cancel.clone();
            let label = identity.label.clone();
            let _ = std::thread::Builder::new()
                .name("perception-vlm-analyze".into())
                .spawn(move || {
                    let gate_cancel = cancel.clone();
                    let gate_admission = admission.clone();
                    let gate_profile = profile.clone();
                    let gate: WorkGate = Arc::new(move || {
                        !gate_cancel.load(Ordering::Acquire)
                            && gate_admission.processing_allowed()
                            && gate_profile.memory_allowed(Stage::Persist)
                            && gate_profile.memory_allowed(Stage::QueryDisplay)
                    });
                    execute_vlm_analysis_in_registry(
                        &works,
                        gate,
                        &admission,
                        &cancel,
                        |is_cancelled| {
                            let Ok((abs, _, _)) =
                                crate::perception_policy::validate_and_resolve_keyframe_path(
                                    &perception.keyframes_dir(),
                                    &rel,
                                )
                            else {
                                return None;
                            };
                            Some(match llm.analyze_image_with_cancel(
                                &abs,
                                crate::perception_policy::VISION_ANALYSIS_PROMPT,
                                Some(crate::perception_policy::VISION_ANALYSIS_MAX_TOKENS),
                                is_cancelled,
                            ) {
                                Ok(res) => ("done", Some(res.text), Some(res.model_id)),
                                Err(memoweave_agent_host::pi_process::AnalyzeImageError::Unsupported) => {
                                    ("skipped_no_vision", None, None)
                                }
                                Err(_) => ("failed", None, None),
                            })
                        },
                        |status, summary, model, still_live| {
                            if !still_live() {
                                return;
                            }
                            if let Some(ref text) = summary {
                                coalescer.append_visual_summary(event_id, text);
                            }
                            if !still_live() {
                                return;
                            }
                            let _ = perception.upsert_event_visual(
                                &crate::perception_policy::EventVisualRecord {
                                    event_id: event_id.to_string(),
                                    keyframe_rel: Some(rel.clone()),
                                    visual_summary: summary,
                                    visual_model: model,
                                    visual_status: status.into(),
                                    window_label: Some(label),
                                    updated_ms: chrono::Utc::now().timestamp_millis(),
                                },
                            );
                        },
                    );
                });
        }
    }
}

/// Runs VLM analysis inside `RootWorkRegistry` so Emergency Stop, `global_control_status()`,
/// `DeletionCoordinator`, and `native_stop_before_exit()` track and cancel it cleanly.
pub(crate) fn execute_vlm_analysis_in_registry(
    works: &Arc<RootWorkRegistry>,
    gate: WorkGate,
    admission: &CaptureAdmission,
    vlm_cancel: &AtomicBool,
    analyze: impl FnOnce(&dyn Fn() -> bool) -> Option<(&'static str, Option<String>, Option<String>)>,
    commit: impl FnOnce(&'static str, Option<String>, Option<String>, &dyn Fn() -> bool),
) {
    let _ = works.execute(UseScope::LongTerm, gate, |permit| {
        let still_live = || {
            permit.is_live()
                && admission.processing_allowed()
                && !vlm_cancel.load(Ordering::Acquire)
        };
        if !still_live() {
            return;
        }
        let is_cancelled = || {
            vlm_cancel.load(Ordering::Acquire)
                || permit.cancellation().load(Ordering::Acquire)
                || !admission.processing_allowed()
                || !permit.is_live()
        };
        let Some((status, summary, model)) = analyze(&is_cancelled) else {
            return;
        };
        // Re-check live authority and Emergency Stop immediately before persisting any side effects.
        if !still_live() {
            return;
        }
        commit(status, summary, model, &still_live);
    });
}

#[cfg(test)]
mod vlm_registry_tests {
    use super::*;
    use crate::work_registry::WorkKind;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn vlm_work_registers_in_work_registry_and_blocks_commit_on_emergency_stop() {
        let stop_signal = Arc::new(AtomicBool::new(false));
        let works = RootWorkRegistry::with_stop_signal(8, stop_signal.clone()).unwrap();
        let admission = CaptureAdmission::with_stop_signal(stop_signal.clone());
        let vlm_cancel = Arc::new(AtomicBool::new(false));
        let committed = Arc::new(AtomicBool::new(false));
        let saw_cancelled = Arc::new(AtomicBool::new(false));

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();

        let w = works.clone();
        let adm = admission.clone();
        let vc = vlm_cancel.clone();
        let com = committed.clone();
        let sc = saw_cancelled.clone();
        let handle = std::thread::spawn(move || {
            let gate_vc = vc.clone();
            let gate_adm = adm.clone();
            let gate: WorkGate = Arc::new(move || {
                !gate_vc.load(Ordering::Acquire) && gate_adm.processing_allowed()
            });
            execute_vlm_analysis_in_registry(
                &w,
                gate,
                &adm,
                &vc,
                |is_cancelled| {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    sc.store(is_cancelled(), Ordering::Release);
                    Some(("done", Some("summary".into()), Some("vision-model".into())))
                },
                |_, _, _, _| {
                    com.store(true, Ordering::Release);
                },
            );
        });

        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(works.active_kind_count(WorkKind::Processing).unwrap(), 1);

        // Trigger Emergency Stop: both stop_signal and works.suspend() engage.
        stop_signal.store(true, Ordering::Release);
        works.suspend().unwrap();
        release_tx.send(()).unwrap();
        handle.join().unwrap();

        assert_eq!(works.active_kind_count(WorkKind::Processing).unwrap(), 0);
        assert!(
            saw_cancelled.load(Ordering::Acquire),
            "combined cancellation closure must reflect Emergency Stop immediately"
        );
        assert!(
            !committed.load(Ordering::Acquire),
            "VLM summary/visual upsert must NOT execute after Emergency Stop"
        );
    }
}
