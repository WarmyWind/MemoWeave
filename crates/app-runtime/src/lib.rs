//! Composition root. This initial slice wires verified outputs; unavailable capabilities stay disabled.
#[cfg(windows)]
mod agent_background;
#[cfg(windows)]
pub mod artifact_registration;
#[cfg(windows)]
mod artifact_admission;
#[cfg(windows)]
mod native_copy_publication;
#[cfg(windows)]
mod pi_preparation;
#[cfg(windows)]
mod preparation_example;
#[cfg(windows)]
mod pi_method_input;
#[cfg(windows)]
mod pi_copy_guard;
mod saved_copy_inputs;
pub mod chat;
pub(crate) mod chat_followups;
#[cfg(windows)]
mod cleanup_scope;
pub mod codex_dispatch;
pub mod desktop_adapter;
#[cfg(windows)]
mod desktop_agent;
#[cfg(windows)]
mod desktop_audio;
#[cfg(windows)]
mod desktop_audio_processing;
#[cfg(windows)]
mod desktop_capture_admission;
#[cfg(windows)]
mod desktop_capture_links;
#[cfg(windows)]
mod desktop_text_expiry;
#[cfg(windows)]
mod desktop_global_control;
#[cfg(windows)]
mod desktop_phone_sync;
#[cfg(windows)]
mod desktop_context;
#[cfg(windows)]
mod desktop_import_index;
#[cfg(windows)]
mod desktop_import_activity;
#[cfg(windows)]
mod profile_capacity;
#[cfg(windows)]
mod desktop_import_speech;
#[cfg(windows)]
mod desktop_imports;
#[cfg(windows)]
mod desktop_modules;
#[cfg(windows)]
mod desktop_observations;
#[cfg(windows)]
pub mod desktop_root;
#[cfg(windows)]
pub mod desktop_migration;
#[cfg(windows)]
mod report_output_picker;
#[cfg(windows)]
mod desktop_onboarding;
#[cfg(windows)]
mod desktop_screen;
#[cfg(windows)]
mod desktop_screen_processing;
#[cfg(windows)]
mod desktop_semantic;
#[cfg(windows)]
mod desktop_semantic_admission;
#[cfg(windows)]
mod desktop_task_admission;
#[cfg(windows)]
mod desktop_task_associations;
#[cfg(windows)]
mod desktop_work;
#[cfg(windows)]
mod desktop_import_analysis;
pub mod event_details;
pub mod feedback_dispatch;
#[cfg(windows)]
mod graph_paths;
#[cfg(windows)]
mod pi_recall_graph;
pub mod import_jobs;
pub mod lifecycle_authority;
pub mod lifecycle_impact;
#[cfg(windows)]
pub mod lifecycle_registry;
#[cfg(windows)]
pub mod native_import;
#[cfg(windows)]
mod native_drop;
#[cfg(windows)]
pub mod native_batch;
pub mod desktop_llm;
pub mod desktop_pi;
mod structured_pi;
mod pi_files;
#[cfg(test)]
mod pi_test_barriers;
mod pi_versions;
mod pi_windows;
mod pi_originals;
mod source_pages;
#[cfg(windows)]
mod processing_imports;
#[cfg(windows)]
mod pi_processing;
#[cfg(windows)]
mod pi_progress;
#[cfg(windows)]
mod pi_query;
#[cfg(windows)]
mod pi_intent;
#[cfg(windows)]
mod pi_documents;
#[cfg(windows)]
mod desktop_discovery;
#[cfg(windows)]
mod native_user_input;
pub mod preparation_context;
#[cfg(windows)]
pub mod profile;
pub mod project_feedback;
mod speaker_feedback;
mod speaker_voice;
mod question_source;
pub mod schema;
#[cfg(all(test, windows))]
#[path = "../../memory/tests/common/mod.rs"]
mod source_fixture;
#[cfg(windows)]
mod temporary_runs;
pub mod timeline;
pub mod work_registry;
#[cfg(windows)]
pub mod imported_memory;
#[cfg(windows)]
mod import_memory_policy;
#[cfg(windows)]
mod desktop_import_memory;
#[cfg(windows)]
mod desktop_notice_health;
#[cfg(windows)]
mod desktop_reminders;
#[cfg(windows)]
pub(crate) mod kb_store;
#[cfg(windows)]
pub(crate) mod kb_perception_store;
#[cfg(windows)]
pub(crate) mod kb_index;
#[cfg(windows)]
pub(crate) mod kb_context;
#[cfg(windows)]
pub(crate) mod kb_weave;
#[cfg(windows)]
pub(crate) mod kb_retrieval_bridge;
pub mod hotword_corrector;
#[cfg(windows)]
pub mod meeting_dual_track;
#[cfg(windows)]
pub mod meeting_echo_suppress;
#[cfg(windows)]
pub mod perception_policy;
#[cfg(windows)]
pub(crate) mod perception_coalescer;
#[cfg(windows)]
pub(crate) mod perception_watcher;
#[cfg(windows)]
pub(crate) mod winhttp_client;
#[cfg(windows)]
pub(crate) mod s3_sigv4;
#[cfg(windows)]
pub mod backup_recovery;
#[cfg(windows)]
pub mod runtime_distribution;
#[cfg(windows)]
pub mod download_mirrors;
#[cfg(windows)]
pub mod app_updater;
#[cfg(windows)]
pub(crate) mod local_file_open;
#[cfg(windows)]
pub mod system_ergonomics;
#[cfg(windows)]
pub(crate) mod usage_telemetry;
pub(crate) mod visual_context;
#[cfg(windows)]
pub(crate) mod user_memory_profile;
#[cfg(windows)]
pub(crate) mod work_briefings;
#[cfg(windows)]
pub(crate) mod kb_vault_interop;
#[cfg(windows)]
pub(crate) mod kb_undo;
#[cfg(windows)]
pub(crate) mod audio_project_filing;
#[cfg(windows)]
pub(crate) mod audio_bookmarks;
#[cfg(windows)]
pub(crate) mod folder_organizer;
#[cfg(windows)]
pub(crate) mod watched_folders;
#[cfg(windows)]
pub(crate) mod kb_backlinks;
#[cfg(windows)]
pub(crate) mod kb_health;
#[cfg(windows)]
pub(crate) mod ui_preferences;
#[cfg(windows)]
pub(crate) mod kb_scoped_export;
#[cfg(windows)]
pub(crate) mod app_control_registry;
#[cfg(windows)]
pub(crate) mod app_control_tools_ui;
#[cfg(windows)]
pub(crate) mod app_control_tools_kb;
#[cfg(windows)]
pub(crate) mod app_control_tools_ops;
#[cfg(windows)]
pub(crate) mod local_mcp_server;
#[cfg(all(test, windows))]
mod app_control_coverage_tests;
#[cfg(all(test, windows))]
mod perception_tests;
#[cfg(all(test, windows))]
mod phase9_batch2_tests;
