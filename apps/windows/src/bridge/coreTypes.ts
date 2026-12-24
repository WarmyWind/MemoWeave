import type { QuickSearchEntity } from '../kbContracts';
import type { AudioKnowledgeActivity, MeetingDualTrackStatus } from './perception';

export interface SourceReference {device_id:string;stream_id:string;sequence:number}
export type DataDeletionSelection={kind:'source';source:SourceReference;original_only:boolean}|{kind:'event';event:string}|{kind:'observation';episode:string};
export interface DataSourceRow {source:SourceReference;label:string;recorded_at:string}
export interface DataControlSettings {work_days:number;audio_days:number;execution_days:number;diagnostic_days:number;retention_revision:number;sources:DataSourceRow[];next:SourceReference|null;source_count:number;remote_inventory_available:boolean;backup_inventory_available:boolean;recent_deletions:DataChangeProgress[];recent_retentions?:DataChangeProgress[];managed_backups?:DataManagedBackup[]}
export interface DataManagedBackup {backup_id:string;operation:string;created_at:string;source_count:number;object_count:number;original_count:number;key_invalidated:boolean;invalidation_pending?:boolean;read_until?:string|null}
export interface BackupRecoveryReview {kind:'backup_recovery_review';backup_id:string;archive_epochs:{policy:number;deletion:number};staged_objects:number;staged_originals:number;status:'awaiting_current_control'}
export type PrimaryExchangeStep =
  'request_controls'|'waiting_for_request'|'write_controls'|'waiting_for_controls'|'confirm_receiver'|'waiting_for_stop_request'|'stop_source'|'waiting_for_receipt'|'source_stopped'|'prepare_receiver'|'publish_receiver'|'receiver_published';
export type PrimaryMigrationCommand =
  {kind:'status'|'enter'|'leave'}|{kind:'create';backup_id:string}|{kind:'open';code:string}|{kind:'advance';step:PrimaryExchangeStep};
export interface PrimaryMigrationView {
  active:boolean;
  backups:{backup_id:string;created_at:string;source_count:number;original_count:number}[];
  folder_name:string|null;
  code:string|null;
  progress:{step:PrimaryExchangeStep;archive:string;source:string;destination:string|null;objects:number;originals:number;prepared_sources:number|null}|null;
}
export interface DataBackupCopy {backup_id:string;key_invalidated:boolean}
export interface DataDeviceCopy {device:string;trust_generation:number;unpaired:boolean;target_count:number;confirmed_targets:number}
export interface DataRetentionDevice {device:string;trust_generation:number;unpaired:boolean;tasks_confirmed:boolean;timeline_confirmed:boolean}
export interface DataImpactPreview {token:string;kind:'deletion'|'retention'|'backup';label:string;source_count:number;due_records:number;current_work_days:number;next_work_days:number|null;independent_files:number;samples:DataSourceRow[];more_sources:boolean;remote_inventory_available:boolean;backup_inventory_available:boolean;device_copies?:DataDeviceCopy[];retention_devices?:DataRetentionDevice[];backup_copies?:DataBackupCopy[];original_count?:number}
export interface DataChangeProgress {token:string;kind:'deletion'|'retention';read_restricted:boolean;local_cleanup_complete:boolean;pending:string[];independent_files:number;work_days:number;remote_inventory_available:boolean;backup_inventory_available:boolean;pending_devices:number;pending_backups:number;completed_local:string[];device_copies?:DataDeviceCopy[];retention_devices?:DataRetentionDevice[];backup_copies?:DataBackupCopy[]}

export interface CaptureControlStatus {snapshot_revision:number;version:number;paused:boolean;local_confirmed:boolean;blocked_by_emergency:boolean;phone_paired?:boolean;endpoints:{id:string;included:boolean;input_stopped:boolean|null;cleanup_finished:boolean|null;last_sequence:number|null;audio_stop_receipt?:AudioStopReceipt;error:string|null}[]}
export interface GlobalControlStatus {snapshot_revision:number;version:number;requested:boolean;blocked:boolean;local_confirmed:boolean;persistence:'saved'|'saving'|'failed';recovery_required?:boolean;phone_paired?:boolean;endpoints:{id:string;confirmed:boolean;last_sequence:number|null;capture_stopped:boolean|null}[]}
export interface PhonePairCode {
  code:string;
  short_code:string;
  expires_in_seconds:number;
}
export interface PhoneSyncDevice {
  device:string;
  generation:number;
  public_key_sha256:string;
  capture_until:{utc:string}|null;
  persistent_sync?:boolean;
  stored_sources:number;
  processed_sources:number;
  confirmed_purge_batches:number;
  latest_control:{version:number;observed:string;received_at:{utc:string};matches_current:boolean;last_sequence:number|null}|null;
}
export interface PhonePairApproval {
  request:string;
  device:string;
  public_key_sha256:string;
  sas_code?:string|null;
}
export interface PhoneSyncSettings {
  listener:string|null;suggested_listener?:string|null;certificate_sha256:string|null;
  can_pair:boolean;can_grant_capture:boolean;policy_revision:number|null;
  pending_approval:PhonePairApproval|null;
  devices:PhoneSyncDevice[];
}
export type PhoneSyncAction =
  |{kind:'get_phone_sync_settings'}|{kind:'start_phone_sync';address:string}|{kind:'stop_phone_sync'}
  |{kind:'create_phone_pair_code'}|{kind:'decide_phone_pairing';request:string;approved:boolean}
  |{kind:'revoke_phone_pairing';device:string;expected_generation:number}
  |{kind:'grant_phone_capture';device:string;expected_generation:number;expected_policy:number;minutes:number;persistent?:boolean}
  |{kind:'pause_phone_capture';device:string;expected_generation:number};
export type PhoneSyncView = {kind:'phone_sync_settings';settings:PhoneSyncSettings}|{kind:'phone_pair_code';pairing:PhonePairCode};
export type Mode = 'local'|'demo'|'ui_contract'|'disconnected';
export type Readiness = 'not_ready'|'ready'|'paused'|'waiting_ack'|'failed';
export interface SourceStatus {id:string;label:string;state:Readiness;detail:string}
export interface MemorySettings {enabled:boolean;policy_revision:number;cleanup_pending:boolean;work_days:number}
export type ImportUse='background'|'template'|'this_question';
export interface ImportGapReason {
  code:
    | 'scanned_or_blank_pdf_page'
    | 'truncated_size_limit'
    | 'docx_header_footer'
    | 'docx_complex_table'
    | 'docx_hidden_or_deleted'
    | 'docx_external_link'
    | 'pdf_xfa_form'
    | 'ocr_partial'
    | 'audio_transcription_pending'
    | string;
  label: string;
  detail?: string;
  count: number;
  severity: 'info' | 'warning';
}
export interface ImportAdoption {id:string;name:string;source:{device_id:string;stream_id:string;sequence:number};revision:{entity_id:string;revision_id:string;number:number};purpose:ImportUse;state:string;units:number;gaps:number;gap_reasons?:ImportGapReason[];processing_ms:number;temporary_run?:string|null}
export interface ImportSelection {id:string;name:string;bytes:number;format:string;expires_in_seconds:number}
export interface BatchFile {id:string;name:string;bytes:number;format:string;sha256:string;modified_at:{utc:string}|null;aliases:{name:string;modified_at:{utc:string}|null}[]}
export interface BatchSelection {id:string;files:BatchFile[];candidate_files:number;duplicate_files:number;issues:{name:string;code:string}[];truncated:boolean;total_bytes:number;expires_in_seconds:number}
export interface BatchItem {id:string;source:ImportAdoption['source'];metadata:BatchFile|null;state:string;attempt:number;gap_reasons?:ImportGapReason[];result:{revision:ImportAdoption['revision'];units:number;gaps:number;gap_reasons?:ImportGapReason[];processing_ms:number}|null}
export interface ImportBatch {receipt_recovered?:boolean;id:string;revision:number;purpose:'background'|'template';expected:number;created_ms:number;cancelled:boolean;items:BatchItem[]}
export interface BatchOverview {receipt_recovered?:boolean;id:string;revision:number;purpose:'background'|'template';expected:number;created_ms:number;cancelled:boolean;counts:Record<string,number>}
export interface ImportMemoryJob {batch:string;item:string;source:ImportAdoption['source'];source_revision:ImportAdoption['revision'];revision:number;attempt:number;state:'queued'|'waiting_model'|'waiting_permission'|'running'|'completed'|'partial'|'failed'|'cancelled';binding:{configuration_revision:number;identity:string}|null;failure:'model_unavailable'|'model_output_rejected'|'source_changed'|'interrupted'|null;result:{model:string;provider:string;configuration_revision:number;input_chunks:number;processed_chunks:number;reused_chunks:number;facts:number;entity_mentions:number;conflicts:number;already_present:number;model_admissions:number;complete:boolean;elapsed_ms:number}|null}
export interface ImportAnalysis {batch:string;item:string;source:ImportAdoption['source'];source_revision:ImportAdoption['revision'];revision:number;attempt:number;operation:string;state:'queued'|'waiting_model'|'waiting_owner'|'running'|'completed'|'partial'|'failed'|'cancelled';result:{job:string;processed_units:number;skipped_units:number;candidates:number;processing_warnings?:string[];complete:boolean;elapsed_ms:number}|null}
export interface VersionMember {source:ImportAdoption['source'];revision:ImportAdoption['revision'];name:string;byte_sha256:string;modified_at:{utc:string}|null;filename_version:{literal:string;ordinal:number[]|null;stated_stage:string|null}|null;embedded_history:'unknown';text_complete:boolean}
export interface VersionSnapshot {algorithm:string;revision_sha256:string;members:VersionMember[];relations:{left:ImportAdoption['source'];right:ImportAdoption['source'];kind:string;strength:string;shared_grams:number;compared_grams:number;reasons:string[]}[];unindexed_sources:ImportAdoption['source'][];complete:boolean}

export interface Status {mode:Mode;today:string;timezone:string;core_ready:boolean;memory_ready?:boolean;global_stopped?:boolean;chat_ready:boolean;detail:string;sources:SourceStatus[];initial_event:string|null}
export interface Item {id:string;occurred_at:{utc:string};title:string;detail:string;source_label:string;keyframe_path?:string|null;visual_summary?:string|null;visual_status?:string|null;visual_model?:string|null}
export interface CalendarDay {date:string;records:number;coverage_known:boolean}
export interface DetailPerson {id:string;name:string;status:string}
export interface DetailAvailability {state:string;reason:string|null}
export interface DetailUnit {id:string;label:string;text:string;start_ms:number|null;end_ms:number|null;speaker:DetailPerson|null;identity_status:string|null;speaker_review_key?:string;unit_index?:number;speaker_label?:string;speaker_cluster_id?:string;speaker_claimed?:boolean;track_role?:'local'|'remote'}
export interface HotwordReplacementProvenance {unit_index:number;from:string;to:string;start_char:number;end_char:number;reason:string}
export interface SourceMediaChunk {handle:string;source_revision:string;mime_type:string;total_bytes:number;offset_bytes:number;next_offset:number;done:boolean;base64:string}
export interface DetailSource {id:string;label:string;source_kind:string;source_revision:string;original_time:string;availability:Record<string,DetailAvailability>;units:DetailUnit[];truncated:boolean;media_handle:string|null;media_kind:string|null;raw_asr_text?:string;hotword_replacements?:HotwordReplacementProvenance[];source_key?:string;track_role?:'local'|'remote';meeting_app?:string}
export interface DetailTask {id:string;title:string;state:string;requester:DetailPerson|null;assignee:DetailPerson|null;due_original:string|null;protected_fields:string[]}
export interface EventDetail {id:string;version:string;stage:string;level:string;extent:string;project:DetailPerson|null;actor:DetailPerson|null;contribution:string;summary:string|null;sources:DetailSource[];tasks:DetailTask[];tasks_available:boolean;missing_sources:number;review_available:boolean;keyframe_path?:string|null;visual_summary?:string|null;visual_status?:string|null;visual_model?:string|null}
export interface ProjectPreview {kind:'project_review_preview';token:string;event_id:string;before:string;after:string;impacts:string[]}
export type DetailContext = 'event'|'observation';
export interface SpeakerPreview {kind:'speaker_review_preview';token:string;record_id:string;before:string;after:string;impacts:string[]}
export type VoiceProfile = {revision:{entity_id:string;revision_id:string;number:number};person:string};
export type VoiceEnrollmentPreview = {kind:'voice_enrollment_preview';token:string;record_id:string;person:string;duration_ms:number};
export type VoiceEnrolled = {kind:'voice_enrolled';record_id:string;sample_count:number;independent_recordings:number;voiced_ms:number};
export interface NativeDropSnapshot {revision:number;selections:ImportSelection[];error:string|null}
export interface OwnerProfile {display_name:string|null;revision:{entity_id:string;revision_id:string;number:number}|null;policy_revision:number;editable:boolean}
export interface WorkProcessingReceipt {job:string;source:ImportAdoption['source'];source_revision:ImportAdoption['revision'];processed_units:number;skipped_units:number;candidates:number;processing_warnings?:string[];complete:boolean;elapsed_ms:number;model_identity?:string}
export interface WorkCandidatePreview {id:string;goal:string;due_original:string|null;reasons:string[]}
export type WorkSource={id:string;source:ImportAdoption['source'];revision:ImportAdoption['revision'];units:number};
export type WorkUnderstandingStatus={kind:'work_understanding_status';model_state:string;owner_ready:boolean;memory_enabled?:boolean;can_process:boolean;model:string|null;external:boolean};
export interface SemanticReceipt {job:string;generation:string;sources:number;documents:number;vectors:number;pending_sources:number;partial_sources:number;elapsed_ms:number}
export type SemanticStatus={kind:'semantic_status';model_state:string;indexed:boolean;building:boolean;can_rebuild:boolean};
export interface QuickSearchEvidence {source:ImportAdoption['source'];source_label:string;exact_text:string;retrievers:string[];score:number;event_id:string|null;occurred_at:string|null}
export interface QuickSearchTask {id:string;title:string;state:string;due_original:string|null}
export interface QuickSearchFact {id:string;predicate:string;summary:string;state:string}
export interface QuickSearchEvent {id:string;title:string;detail:string;occurred_at:string|null}
export interface QuickSearchResults {query:string;semantic_used:boolean;semantic_available?:boolean;elapsed_ms:number;evidence:QuickSearchEvidence[];tasks:QuickSearchTask[];facts:QuickSearchFact[];events:QuickSearchEvent[];entities?:QuickSearchEntity[]}

export interface WorkTask {id:string;revision:ImportAdoption['revision'];title:string;state:string;acceptance:string;due_original:string|null;due_display:string;due_confirmed:boolean;requirements:string[];snoozed_until?:{utc:string}|null;read_only?:boolean}
export interface ReviewCandidate {id:string;title:string;source_label:string;due_original:string|null;can_confirm:boolean}
export type TaskControl='snooze15_minutes'|'start'|'complete'|'cancel'|'reopen'|'accept'|'decline';
export type CandidatePreview={kind:'task_candidate_preview';token:string;title:string;quote:string;source_label:string;decision:'confirm'|'dismiss';impacts:string[]};
export type QueueView={kind:'work_queue';tasks:WorkTask[];candidates:ReviewCandidate[];next_task:string|null;next_candidate:string|null;policy_revision:number};
export type AudioInputKind='microphone'|'computer';
export interface AudioInputOption {id:string;label:string;input:AudioInputKind;default:boolean;isolated_voice_available?:boolean}
export interface AudioStopReceipt {stream_id:string;stopped_at:string;last_captured_sequence:number;last_submitted_sequence:number;outcome:'stopped'|'stream_invalidated'}
export interface AudioCaptureState {input:AudioInputKind;label:string;state:string;frames:number;stored_chunks:number;recognized_units:number;processing_failures:number;voice_matching?:boolean;proactive?:boolean;vad_speech_active?:boolean;input_stopped:boolean;cleanup_pending:boolean;last_captured_sequence:number|null;gap_intervals:number|null;stop_receipt?:AudioStopReceipt}
export type AudioStatus={kind:'audio_capture_status';model_state:string;inputs:AudioCaptureState[];proactive_enabled?:boolean;proactive_phase?:string;preferred_microphone?:string|null;meeting_dual_track?:MeetingDualTrackStatus;processing_stage?:'idle'|'listening'|'recording'|'transcribing'|'filing'|string;recent_activities?:AudioKnowledgeActivity[];last_activity_at_ms?:number|null};
export interface OnboardingProgress {revision:number;step:0|1|2|3|null;steps:[OnboardingStepState,OnboardingStepState,OnboardingStepState,OnboardingStepState];dismissed:boolean}
export type OnboardingStepState='pending'|'read'|'skipped';
export interface SystemReminderStatus {revision:number;enabled:boolean;permission:string;registration_ready:boolean;unread:number;omitted:number}
export interface SystemReminderItem {token:string;state:string;scheduled_at:{utc:string}|null;date_only:boolean;outcome_unknown:boolean;task_id:string|null;title:string|null;read:boolean;action:string}
export type SystemReminderView={kind:'system_reminders';status:SystemReminderStatus;items:SystemReminderItem[]};
export interface ScreenWindowOption {id:string;label:string}
export interface ScreenCaptureState {label:string;state:string;frames:number;stored_frames:number;parsed_frames:number;processing_failures:number;input_stopped:boolean;cleanup_pending:boolean;last_source:{device_id:string;stream_id:string;sequence:number}|null}
export type ScreenStatus={kind:'screen_capture_status';model_state:string;worker_ready:boolean;input:ScreenCaptureState|null};
export type ObservationList={kind:'work_observations';items:{id:string;label:string;time_label:string;units:number}[];next:string|null};
export type ObservationDetail={kind:'work_observation_detail';episode:string;units:{source:{device_id:string;stream_id:string;sequence:number};revision:{entity_id:string;revision_id:string;number:number};label:string;text:string;time_label:string;original_available:boolean}[];truncated:boolean};
export interface GraphNode {id:string;kind:string;label:string;entity:string|null;source:ImportAdoption['source']|null;revision:ImportAdoption['revision']|null;time_label:string|null;availability:string}
export interface GraphEdge {from:string;to:string;relation:string;evidence_key:string;status:string}
export interface GraphFocus {node:string;hops:1|2}
export interface MemoryGraph {epochs:{policy:number;deletion:number};center:string|null;nodes:GraphNode[];edges:GraphEdge[];truncated:boolean;next:string|null;gaps?:('owner_page'|'query_budget')[];anchors?:string[]}
export interface GraphNodeDetail {node:GraphNode;version:string;fact:{state:'unconfirmed'|'user_confirmed'|'conflict';predicate:string;fields:Record<string,unknown>;confirmed_fields:string[];recorded_at:string;effective_time:string}|null;sources:DetailSource[];sources_truncated:boolean}
export interface GraphEdgeDetail {edge:GraphEdge;from_label:string;to_label:string;origin:string;sources:DetailSource[];sources_truncated:boolean}
export interface Notice {id:string;task:string;attempt:number;sequence:number;category:string;state:string;title:string;completed:number|null;total:number|null;action:string|null;detail?:string|null;read:boolean;dismissed:boolean}
export interface NoticeSnapshot {revision:number;unread:number;omitted:number;items:Notice[]}

type SpeakerReviewAction = {kind:'search_speaker_people';name:string}|{kind:'create_speaker_person';context:DetailContext;record_id:string;version:string;segment_key:string;name:string}|{kind:'suggest_voice_person';context:DetailContext;record_id:string;version:string;segment_key:string;single_speaker_reviewed:boolean}|{kind:'preview_speaker_review';context:DetailContext;record_id:string;version:string;segment_key:string;person:string}|{kind:'apply_speaker_review';token:string};
type VoiceAction = {kind:'preview_voice_enrollment';context:DetailContext;record_id:string;version:string;segment_key:string}|{kind:'apply_voice_enrollment';token:string;authorized_single_speaker:boolean}|{kind:'get_voice_profiles';after:string|null}|{kind:'revoke_voice_profile';expected_revision:VoiceProfile['revision']};
type VoiceView = VoiceEnrollmentPreview|VoiceEnrolled|{kind:'voice_profiles';items:VoiceProfile[];next:string|null}|{kind:'voice_profile_revoked';profile:string};
type SpeakerReviewView = {kind:'speaker_people';options:DetailPerson[]}|SpeakerPreview|{kind:'voice_person_suggestion';record_id:string;candidate:DetailPerson|null}|{kind:'speaker_review_applied';record_id:string;revision:{entity_id:string;revision_id:string;number:number};requires_reassessment:boolean};
type BatchAction={kind:'get_import_memory_progress';batch:string}|{kind:'retry_import_memory';batch:string}|{kind:'choose_import_batch';folder:boolean}|{kind:'get_import_batch';batch:string}|{kind:'discard_import_batch';batch:string}|{kind:'adopt_import_batch';batch:string;purpose:ImportUse;expected_policy:number}|{kind:'get_import_batches'}|{kind:'get_import_batch_progress';batch:string}|{kind:'cancel_import_batch';batch:string}|{kind:'retry_import_batch';batch:string}|{kind:'retry_import_item';batch:string;source:ImportAdoption['source']}|{kind:'get_import_analysis';batch:string}|{kind:'retry_import_analysis';batch:string}|{kind:'get_document_versions';sources:ImportAdoption['source'][]};
type BatchView={kind:'import_memory_progress';batch:string;items:ImportMemoryJob[]}|{kind:'import_batch_selected';selection:BatchSelection|null}|{kind:'import_batch_discarded';batch:string}|{kind:'import_batch_progress';batch:ImportBatch}|{kind:'import_batches';batches:BatchOverview[]}|{kind:'import_analysis';batch:string;items:ImportAnalysis[]}|{kind:'document_versions';snapshot:VersionSnapshot};
type WorkAction={kind:'process_work_source';source:WorkSource['source'];expected_revision:WorkSource['revision'];expected_policy:number}|{kind:'cancel_work_source_analysis';source:WorkSource['source'];expected_revision:WorkSource['revision']}|{kind:'get_work_understanding_status'}|{kind:'process_imported_work';source:ImportAdoption['source'];expected_revision:ImportAdoption['revision'];expected_policy:number}|{kind:'cancel_imported_work';source:ImportAdoption['source'];expected_revision:ImportAdoption['revision']};
type WorkView=WorkUnderstandingStatus|{kind:'work_processed';receipt:WorkProcessingReceipt;candidates:WorkCandidatePreview[]}|{kind:'work_cancelled';cleanup_pending:boolean};
type SemanticAction={kind:'get_semantic_status'}|{kind:'quick_search';query:string;limit?:number}|{kind:'rebuild_semantic_index';expected_policy:number}|{kind:'cancel_semantic_rebuild'};
type SemanticView=SemanticStatus|{kind:'quick_search_results';results:QuickSearchResults}|{kind:'semantic_rebuilt';receipt:SemanticReceipt}|{kind:'semantic_rebuild_cancelled';cleanup_pending:boolean};
type TaskAction={kind:'set_work_task_deadline';task:ImportAdoption['revision'];date:string;time:string|null;expected_policy:number}|{kind:'get_work_queue';task_after:string|null;candidate_after:string|null}|{kind:'preview_task_candidate';candidate:string;decision:'confirm'|'dismiss'}|{kind:'apply_task_candidate';token:string}|{kind:'control_work_task';task:ImportAdoption['revision'];control:TaskControl;expected_policy:number};
type TaskView=QueueView|CandidatePreview|{kind:'task_candidate_applied';candidate:string;task:ImportAdoption['revision']|null;decision:'confirm'|'dismiss'}|{kind:'work_task_changed';task:WorkTask};
type AudioAction={kind:'list_audio_inputs'}|{kind:'get_audio_capture_status'}|{kind:'start_audio_input'|'start_isolated_voice_input';selection:string;expected_policy:number}|{kind:'stop_audio_input';input:AudioInputKind}|{kind:'pause_audio_input';input:AudioInputKind}|{kind:'resume_audio_input';input:AudioInputKind;expected_policy:number}|{kind:'set_proactive_audio';enabled:boolean;preferred_label?:string|null;expected_policy:number};
type AudioView=AudioStatus|{kind:'audio_inputs';options:AudioInputOption[];policy_revision:number};
type NativeDropAction={kind:'get_native_drops'}|{kind:'claim_builtin_drop';session:string;id:string}|{kind:'claim_chat_drop';id:string;expected_policy:number}|{kind:'attach_dropped_file';name:string;bytes_base64:string;expected_policy:number}|{kind:'attach_builtin_dropped_file';session:string;name:string;bytes_base64:string}|{kind:'discard_native_drop';id:string};
type OnboardingAction={kind:'get_onboarding_progress'}|{kind:'save_onboarding_progress';expected_revision:number;step:OnboardingProgress['step'];steps:OnboardingProgress['steps'];dismissed:boolean};
type SystemReminderAction={kind:'take_system_notification_activation'}|{kind:'get_system_reminders';list:boolean}|{kind:'set_system_reminders';enabled:boolean;expected_revision:number}|{kind:'probe_system_notifications'}|{kind:'open_system_reminder';token:string}|{kind:'dismiss_system_reminder';token:string}|{kind:'get_work_task';id:string};
type ScreenAction={kind:'list_screen_windows'}|{kind:'get_screen_capture_status'}|{kind:'start_screen_window';selection:string;expected_policy:number}|{kind:'stop_screen_capture'}|{kind:'pause_screen_capture'}|{kind:'resume_screen_capture';expected_policy:number};
type ScreenView=ScreenStatus|{kind:'screen_windows';options:ScreenWindowOption[];policy_revision:number};
type ObservationAction={kind:'list_work_observations';after:string|null}|{kind:'read_work_observation';episode:string}|{kind:'read_observation_sources';episode:string};
type ObservationView=ObservationList|ObservationDetail;
type GraphAction={kind:'get_memory_neighborhood';event:string|null;after:string|null;node:string;hops:1|2}|{kind:'read_graph_node';event:string|null;after:string|null;node:string;focus?:GraphFocus|null}|{kind:'read_graph_edge';event:string|null;after:string|null;focus:GraphFocus|null;edge:GraphEdge}|{kind:'read_graph_source_media';handle:string}|{kind:'get_memory_graph';event:string|null;after:string|null}|{kind:'get_notifications'}|{kind:'acknowledge_notification';id:string;dismiss:boolean};
type GraphView={kind:'graph_node_detail';detail:GraphNodeDetail}|{kind:'graph_edge_detail';detail:GraphEdgeDetail}|{kind:'memory_graph';graph:MemoryGraph}|{kind:'notifications';snapshot:NoticeSnapshot};

export type CoreDesktopAction =
  |{kind:'primary_migration';command:PrimaryMigrationCommand}|PhoneSyncAction
  |{kind:'get_data_settings';after:SourceReference|null}|{kind:'set_retention_days';audio_days?:number|null;work_days?:number|null;execution_days?:number|null;diagnostic_days?:number|null}|{kind:'preview_data_deletion';selection:DataDeletionSelection}|{kind:'preview_work_retention';work_days:number}|{kind:'preview_managed_backup';include_originals:boolean}|{kind:'review_managed_backup';backup_id:string}|{kind:'apply_data_change';token:string}|{kind:'get_data_change';token:string}|{kind:'retry_data_cleanup';token:string}|{kind:'discard_data_preview';token:string}
  |{kind:'get_capture_control'}|{kind:'pause_all_capture'}|{kind:'resume_paused_capture';expected_version:number}|{kind:'get_global_control'}|{kind:'emergency_stop'}|{kind:'resume_global_work';expected_version:number}
  |SystemReminderAction|OnboardingAction|NativeDropAction|BatchAction|GraphAction|ObservationAction|ScreenAction|WorkAction|SemanticAction|TaskAction|AudioAction|SpeakerReviewAction|VoiceAction
  |{kind:'get_status'}|{kind:'get_memory_settings'}|{kind:'set_memory_settings';enabled:boolean;expected_policy:number}|{kind:'timeline_page';date:string;cursor:string|null}|{kind:'calendar_overview';year:number;month:number|null}|{kind:'timeline_changes';date:string;snapshot_id:string}|{kind:'locate_event';event_id:string}|{kind:'event_detail';event_id:string}|{kind:'read_source_media';handle:string}|{kind:'read_source_media_chunk';handle:string;offset_bytes:number;max_bytes?:number}|{kind:'search_projects';name:string}|{kind:'preview_project_review';event_id:string;version:string;project:string|null}|{kind:'apply_project_review';token:string}
  |{kind:'get_owner_profile'}|{kind:'set_owner_profile';display_name:string;expected_revision:OwnerProfile['revision'];expected_policy:number}|{kind:'confirm_person_candidate';name:string;identity?:string|null;project_role?:string|null}
  |{kind:'choose_import_file'}|{kind:'discard_import_file';id:string}|{kind:'get_import_status'}|{kind:'adopt_import_file';id:string;purpose:ImportUse;expected_policy:number}|{kind:'cancel_import_file';id:string}|{kind:'close_temporary_import';id:string};

export type CoreDesktopView =
  |{kind:'primary_migration';migration:PrimaryMigrationView}|PhoneSyncView|BackupRecoveryReview
  |{kind:'data_settings';settings:DataControlSettings}|{kind:'data_preview';preview:DataImpactPreview}|{kind:'managed_backup';backup:DataManagedBackup}|{kind:'data_progress';progress:DataChangeProgress}|{kind:'data_preview_discarded';token:string}
  |{kind:'capture_control';control:CaptureControlStatus}|{kind:'global_control';control:GlobalControlStatus}
  |{kind:'system_reminder_activation';token:string|null;open_settings:boolean}|SystemReminderView|{kind:'work_task';task:WorkTask}|{kind:'onboarding_progress';progress:OnboardingProgress}|{kind:'native_drops';snapshot:NativeDropSnapshot}
  |BatchView|GraphView|ObservationView|ScreenView|WorkView|SemanticView|TaskView|AudioView|SpeakerReviewView|VoiceView
  |{kind:'status';status:Status}|{kind:'memory_settings';settings:MemorySettings}|{kind:'timeline';date:string;items:Item[];next_cursor:string|null;coverage:string;snapshot_id?:string|null;snapshot_watermark?:number}|{kind:'calendar';year:number;month:number|null;days:CalendarDay[];watermark:number}|{kind:'timeline_delta';date:string;snapshot_id:string;new_count:number;unavailable_ids:string[]}|{kind:'located';event_id:string;date:string;cursor?:string|null}|{kind:'event_detail';detail:EventDetail}|{kind:'source_media';handle:string;mime_type:string;base64:string;source_revision:string}|({kind:'source_media_chunk'}&SourceMediaChunk)|{kind:'project_options';options:DetailPerson[]}|ProjectPreview|{kind:'project_review_applied';event_id:string;revision:{entity_id:string;revision_id:string;number:number};requires_reassessment:boolean}
  |{kind:'owner_profile';profile:OwnerProfile}|{kind:'person_confirmed';person:string;name:string}
  |{kind:'import_file_selected';selection:ImportSelection|null}|{kind:'import_file_discarded';id:string}|{kind:'import_status';parser_ready:boolean;temporary_ready:boolean;image_text_state:string;speech_state:string}|{kind:'import_adopted';adoption:ImportAdoption}|{kind:'import_cancelled';id:string}|{kind:'temporary_import_closed';id:string;cleanup_pending:boolean};
