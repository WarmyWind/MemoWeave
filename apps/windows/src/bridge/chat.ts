import type {
  LlmProviderId,
  PiCliAuthImportResult,
  PiLocalAuthInfo,
  PiOauthStartOptions,
  PiOauthStatus,
  PiProviderCatalog,
  ProviderCredentialStatus,
  ProviderSecretChanges,
} from '../features/settings/piContracts';
import type { ImportAdoption, ImportSelection, ImportUse, VersionMember } from './coreTypes';
import { BridgeError, rawInvokeRequest } from './invoke';

export type ExternalAuthStatus = 'ready' | 'expired' | 'missing' | 'unknown';
export interface ExternalAgentReauthResult {agent_id:string;command:string;launched:boolean;message:string}
export interface UsageDailyBucket {date:string;turns:number;succeeded_turns:number;warm_reused_turns?:number;input_tokens:number;output_tokens:number;median_latency_ms:number}
export interface UsageHarnessBucket {harness:string;model?:string;turns:number;succeeded_turns:number;warm_reused_turns:number;input_tokens:number;output_tokens:number;median_latency_ms:number}
export interface UsageTelemetrySummary {days:number;total_turns:number;succeeded_turns:number;warm_reused_turns:number;total_input_tokens:number;total_output_tokens:number;median_latency_ms:number;daily:UsageDailyBucket[];by_harness:UsageHarnessBucket[]}

export type CodexExecutionMode = 'read_only' | 'request_approval' | 'full_access';
export interface CodexToolStep {id:string;kind:string;summary:string;status:string}
export interface CodexApprovalRequest {request_id:string;method:string;summary:string;details:string}
export interface AgentModelOption {provider:string;id:string;label?:string}
export interface HarnessTuningPref {provider?:string;model?:string;reasoning?:string}
export type BudgetResetPeriod = 'manual' | 'daily' | 'monthly';
export interface AgentBudgetView {
  account: string;
  harness_id: ExternalBackend;
  spent: number;
  reserved: number;
  limit: number;
  remaining?: number;
  unlimited: boolean;
  reset_period: BudgetResetPeriod;
  last_reset_at?: string;
}
export interface UpdateAgentBudgetInput {
  harness_id?: ExternalBackend | null;
  limit_tokens?: number | null;
  unlimited?: boolean | null;
  reset_period?: BudgetResetPeriod | null;
}
export interface AgentSettings {background_enabled:boolean;background_provider:string|null;memory_enabled?:boolean;execution_mode?:CodexExecutionMode;workspace_label?:string;workspace_custom?:boolean;configuration_state:string;configured:boolean;enabled:boolean;provider:string|null;model:string|null;available_models?:AgentModelOption[];policy_revision:number;cleanup_pending:boolean;token_limit:number;spent:number;reserved:number;harness_id?:ExternalBackend;budget?:AgentBudgetView;harness_budgets?:AgentBudgetView[];auth_status?:ExternalAuthStatus;auth_hint?:string;reauth_command?:string}
export interface LlmChoice {provider:LlmProviderId;endpoint:string;base_url?:string|null;model:string;route:'loopback'|'external_https';auth_mode?:string|null;project?:string|null;location?:string|null;service_account_path?:string|null;aws_region?:string|null;aws_profile?:string|null;proxy_mode?:string|null;proxy_url?:string|null;client_id?:string|null;supports_image?:boolean|null}
export interface LlmSettings {revision:number;choice:LlmChoice|null;has_credential:boolean;has_api_key?:boolean;has_client_secret?:boolean;has_oauth_credentials?:boolean;oauth_expires_at?:number|null;oauth_account_label?:string|null;provider_credentials?:Record<string,ProviderCredentialStatus>}
export type CredentialChange={kind:'keep'}|{kind:'clear'}|{kind:'replace';secret:string};
export interface LlmProbeResult {schema_version:number;state:'connected'|'failed';code:string|null;requests:number|null;pi_version:string;provider?:string|null;modelId?:string|null;resolvedApi?:string|null;supportsImage?:boolean|null;latencyMs?:number|null;replyPreview?:string|null;requiresClientCredentials?:boolean|null;message?:string|null}
export interface CrossModalEvidenceItem {
  id: string;
  modality: string;
  title: string;
  excerpt: string;
  occurred_date?: string | null;
  occurred_time?: string | null;
  occurred_ms?: number | null;
  source_label: string;
  citation_tag: string;
  linked_node_ids?: string[];
  correlation_reasons?: string[];
  relevance_score?: number;
}
export interface CrossModalLink {
  modality_a: string;
  item_a_id: string;
  modality_b: string;
  item_b_id: string;
  reason: string;
  time_delta_minutes?: number | null;
}
export interface DecisionSnapshot {
  id: string;
  title: string;
  date?: string | null;
  modality: string;
  value: string;
  excerpt: string;
}
export interface DecisionEvolution {
  subject: string;
  dimension: string;
  status: string;
  previous: DecisionSnapshot;
  latest: DecisionSnapshot;
  summary: string;
}
export interface OpenCommitment {
  id: string;
  text: string;
  owner?: string | null;
  due_hint?: string | null;
  subject?: string | null;
  source_id: string;
  source_label: string;
  modality: string;
  occurred_date?: string | null;
  evidence_quote: string;
  confidence?: number;
}
export interface ChatCitation {
  id: string;
  label: string;
  text: string;
  truncated: boolean;
  source_kind?: string;
  modality?: string | null;
  occurred_date?: string | null;
  occurred_time?: string | null;
  occurred_at?: string | null;
  citation_tag?: string | null;
  correlation_reasons?: string[];
}
export interface ChatMessage {
  id: string;
  state: string;
  detail: string;
  error_code?: string;
  error_detail?: string;
  answer: unknown | null;
  markdown?: string | null;
  execution_mode?: CodexExecutionMode | null;
  tool_steps?: CodexToolStep[];
  pending_approval?: CodexApprovalRequest | null;
  thinking_summary?: string;
  citations: ChatCitation[];
  cross_modal_evidence?: CrossModalEvidenceItem[];
  cross_modal_links?: CrossModalLink[];
  decision_evolutions?: DecisionEvolution[];
  open_commitments?: OpenCommitment[];
  followups?: string[];
  query_revision: number;
  can_adjust: boolean;
  scope_label: string;
}
export interface ChatHistoryTurn {question:string;answer:string}
export interface SavedChatTurn {id:string;question:string;answer:string;citations:ChatCitation[];state:string;tool_steps?:CodexToolStep[];workspace_view?:unknown;model?:string|null;thinking_summary?:string;cross_modal_evidence?:CrossModalEvidenceItem[];cross_modal_links?:CrossModalLink[];decision_evolutions?:DecisionEvolution[];open_commitments?:OpenCommitment[];followups?:string[];created_at_ms:number}
export interface SavedChatSession {id:string;title:string;backend:string;model:string|null;updated_at_ms:number;pinned?:boolean;custom_title?:boolean;source?:string|null;turns:SavedChatTurn[]}

export interface BuiltinToolStep {id:string;tool:'select_preparation_task'|'memory_search'|'find_confirmed_methods'|'read_memory_source'|'list_session_documents'|'read_session_document'|'read_selected_window'|'observe_window_controls'|'act_on_window_control'|'write_markdown'|'write_docx'|'list_agent_skills'|'read_agent_skill'|'unknown';state:'running'|'waiting_approval'|'completed'|'failed'|'cancelled';failure:'denied'|'invalid'|'unavailable'|'stale'|'not_approved'|'interrupted'|null;method?:string|null;query?:string|null;hit_count?:number|null;summary?:string|null}
export type BuiltinScopeChoice={kind:'automatic'}|{kind:'general'}|{kind:'project';project:string};
export interface BuiltinQueryScope {revision:number;choice:BuiltinScopeChoice;label:string;events:{id:string;label:string}[];read_only:boolean;can_adjust:boolean}
export interface BuiltinTurn {id:string;question:string;answer:string;state:string;citations:ChatCitation[];cross_modal_evidence?:CrossModalEvidenceItem[];cross_modal_links?:CrossModalLink[];decision_evolutions?:DecisionEvolution[];open_commitments?:OpenCommitment[];followups?:string[];tool_calls:number;model_requests?:number;steps?:BuiltinToolStep[];failure?:'unavailable'|'rejected_response'|'timed_out'|'budget_exhausted'|'agent_failed'|null;failure_detail?:{code:string;http_status:number|null}|null;query_scope?:BuiltinQueryScope|null;can_record_preparation_exception?:boolean}
export interface MethodDefinition {
  title:string;purpose:string;project:string|null;audience:string|null;parameters:BuiltinMethodParameter[];
  steps:{instruction:string;verification:string}[];prerequisites:string[];
  exceptions:{condition:string;response:string}[];versions:{component:string;version:string}[];
}
export interface MethodEntry {
  revision:{entity_id:string;revision_id:string;number:number};
  state:'candidate'|'awaiting_review'|'confirmed'|'needs_revalidation'|'disabled';
  project_label:string|null;
  definition:MethodDefinition;
  provenance?:{model:string;steps:PreparationExample[][];exceptions:PreparationExample[][];unknowns:string[]}|null;
}
export interface PreparationExample {
  id:string;kind:'executed_normal'|'executed_exception';label:string;project_label:string|null;
  occurred:{kind:'known';at:BuiltinMethodTime}|{kind:'interval';range:{start:BuiltinMethodTime;end:BuiltinMethodTime}}|{kind:'unknown'};
}
export type MethodExtractionAction={kind:'extract_builtin_method';input:{operation:string;examples:string[];purpose:string;expected_policy:number;expected_agent:number;expected_model:number}};
export interface BuiltinWindowScope {revision:number;ready:boolean;selected_label:string|null;observations:number;control_ready?:boolean;control_allowed?:boolean;control_blocked?:boolean}
export interface BuiltinDocument {id:string;name:string;purpose:ImportUse;units:number;gaps:number}
export type BuiltinMethodParameterType='text'|'entity'|'period'|'document_version'|'file_reference'|'audience'|'integer'|'decimal'|'boolean';
export interface BuiltinMethodParameter {key:string;label:string;value_type:BuiltinMethodParameterType;required:boolean}
export interface BuiltinMethodCondition {key:string;label:string}
export interface BuiltinMethodOption {id:string;title:string;purpose:string;project:string|null;audience:string|null;parameters:BuiltinMethodParameter[];prerequisites:BuiltinMethodCondition[];exceptions:BuiltinMethodCondition[];components:string[]}
interface BuiltinMethodTime {utc:string;original_timezone:string;uncertainty_ms:number}
export type BuiltinMethodValue={kind:'text'|'entity'|'document';value:string}|{kind:'period';value:{start:BuiltinMethodTime;end:BuiltinMethodTime}}|{kind:'boolean';value:boolean};
export interface BuiltinMethodInput {option:string;project:string|null;audience:string|null;parameters:{key:string;value:BuiltinMethodValue}[];prerequisites:{key:string;confirmed:boolean}[];exceptions:{key:string;confirmed:boolean}[];component_versions:Record<string,string>}
export interface RelatedProcessing {ticket:string;phase:'choose'|'waiting'|'blocked'|'continuing'|'ready';items:{id:string;label:string;state:string;phase:string;pending:boolean;ready:boolean;can_wait:boolean}[];incomplete:boolean;relation_uncertain:boolean;gaps?:string[]}
export type BuiltinDocumentSelection={kind:'builtin_document_selected';session:string;selection:ImportSelection|null;purpose:ImportUse;policy_revision:number;model_revision:number;model:string;requires_external_consent:boolean};
export interface BuiltinPreparation {task:string;task_revision:{entity_id:string;revision_id:string;number:number};title:string;formats:string[];verified_formats:string[];retry_format?:'markdown'|'docx';state:'preparing'|'awaiting_acceptance'|'stage_pending'|'partial'|'output_unknown';task_state:string}
export interface BuiltinCopyPublication {state:'saved_copy'|'pending';work_event:string|null;source:{device_id:string;stream_id:string;sequence:number}|null;temporary:boolean;code:string|null}
export interface BuiltinSession {preparation?:BuiltinPreparation|null;method_options?:BuiltinMethodOption[];id:string;related_processing?:RelatedProcessing|null;documents?:BuiltinDocument[];window?:BuiltinWindowScope|null;snapshot_revision:number;mode:'request_approval'|'auto_approve'|'full_access';mode_revision:number;busy:boolean;turns:BuiltinTurn[];context_cleared:boolean;approval:{ticket:string;tool:string;name:string;preview:string;parameters_sha256:string}|null;artifacts:{id:string;name:string;sha256:string;bytes:number;input_binding_sha256?:string|null;publication?:BuiltinCopyPublication|null}[];version_choice:{ticket:string;snapshot_sha256:string;groups:{member:VersionMember;preview:string;preview_truncated:boolean}[][];complete:boolean}|null}
export type BuiltinTurnTarget={turn:string;scope_revision:number};
export interface ExternalAgent {id:string;label:string;installed:boolean;executable:string|null;executable_sha256:string|null;version:string|null;configuration:string;protocol:string;readonly_query:boolean;execution_modes:string[];code:string;provider?:string;model?:string;available_models?:AgentModelOption[];auth_status?:ExternalAuthStatus;auth_hint?:string;reauth_command?:string}
export interface AgentDiscovery {schema_version:number;agents:ExternalAgent[];model_send:boolean;elapsed_ms:number}
export type ExternalBackend='codex'|'agy'|'pi'|'hermes';
export interface CodexBinding {executable:string;executable_sha256:string;harness_version:string;protocol_sha256:string;configuration_sha256:string;provider:string;model:string;reasoning?:string|null}
export interface AgentSelection {schema_version:number;revision:number;choice:{backend:'builtin_pi'}|{backend:ExternalBackend;binding:CodexBinding}}

type MethodAction={kind:'get_builtin_methods';after:string|null}|{kind:'get_preparation_examples';after:string|null}|MethodExtractionAction|{kind:'record_preparation_example';event:string}|{kind:'record_preparation_exception';session:string;turn:string}|{kind:'save_builtin_method';operation:string;expected:MethodEntry['revision']|null;expected_policy:number;definition:MethodDefinition}|{kind:'review_builtin_method';expected:MethodEntry['revision'];expected_policy:number;review:'confirm'|'disable'};
type MethodView={kind:'builtin_method_library';methods:MethodEntry[];next:string|null;memory_enabled:boolean;policy_revision:number}|{kind:'preparation_example_recorded';example:string}|{kind:'preparation_example_library';examples:PreparationExample[];next:string|null;policy_revision:number;model:{provider:LlmProviderId;name:string;external:boolean;agent_revision:number;model_revision:number}|null}|{kind:'builtin_method_changed';method:MethodEntry;policy_revision:number};
type DocumentAction={kind:'choose_builtin_document';session:string}|{kind:'adopt_builtin_document';session:string;id:string;expected_policy:number;expected_model_revision:number;allow_external:boolean}|{kind:'remove_builtin_document';session:string;id:string};
type WindowAction={kind:'list_builtin_windows';session:string}|{kind:'select_builtin_window';session:string;selection:string;expected_revision:number;expected_model_revision:number;allow_external:boolean;allow_control?:boolean}|{kind:'withdraw_builtin_window';session:string;expected_revision:number};
type WindowView={kind:'builtin_windows';session:string;revision:number;model_revision:number;requires_external_consent:boolean;model:string;options:{id:string;label:string}[]};
type BuiltinAction=MethodAction|{kind:'choose_related_processing';session:string;ticket:string;decision:'wait'|'continue_current'|'cancel_request'}|DocumentAction|WindowAction|{kind:'choose_builtin_versions';session:string;ticket:string;snapshot_sha256:string;sources:ImportAdoption['source'][];compare_separately:boolean}|{kind:'decide_builtin_tool';session:string;ticket:string;approve:boolean}|{kind:'open_builtin_artifact';session:string;artifact:string}|{kind:'get_builtin_agent_status'}|{kind:'open_builtin_session'}|{kind:'get_builtin_session';session:string}|{kind:'send_builtin_message';session:string;text:string}|{kind:'send_scoped_builtin_message';session:string;text:string;event_refs:string[]}|{kind:'send_builtin_method';session:string;text:string;input:BuiltinMethodInput}|{kind:'requery_builtin_message';session:string;turn:string;expected_revision:number;scope:BuiltinScopeChoice}|{kind:'retry_builtin_preparation';session:string;expected:BuiltinTurnTarget}|{kind:'set_builtin_session_mode';session:string;expected_revision:number;mode:BuiltinSession['mode']}|{kind:'cancel_builtin_session';session:string;expected:BuiltinTurnTarget}|{kind:'close_builtin_session';session:string};
type BuiltinView=MethodView|BuiltinDocumentSelection|WindowView|{kind:'builtin_artifact_opened';artifact:string}|{kind:'builtin_agent_status';ready:boolean;model:string|null;local_only:boolean;provider:LlmChoice['provider']|null;memory_query_allowed:boolean}|{kind:'builtin_session';session:BuiltinSession}|{kind:'builtin_session_closed';session:string};
type LlmAction={kind:'get_import_memory_settings'}|{kind:'set_import_memory_settings';enabled:boolean;expected_policy:number;expected_model_revision:number}|{kind:'get_builtin_memory_consent'}|{kind:'set_builtin_memory_consent';enabled:boolean;expected_policy:number;expected_model_revision:number}|{kind:'get_llm_settings'}|{kind:'save_llm_settings';expected_revision:number;choice:LlmChoice;credential?:CredentialChange;secrets?:ProviderSecretChanges|null}|{kind:'probe_llm_connection';expected_revision:number}|{kind:'cancel_llm_probe'}|{kind:'get_llm_probe_status'}|{kind:'list_pi_providers'}|{kind:'detect_pi_local_auth'}|{kind:'import_pi_cli_auth'}|{kind:'start_pi_oauth_login';provider:string;options?:PiOauthStartOptions}|{kind:'get_pi_oauth_status'}|{kind:'submit_pi_oauth_input';session_id:string;value:string}|{kind:'cancel_pi_oauth_login';session_id?:string|null}|{kind:'logout_pi_provider';provider:string}|{kind:'open_external_url';url:string};
type LlmView={kind:'import_memory_settings';enabled:boolean;requires_external:boolean;model_revision:number}|{kind:'builtin_memory_consent';enabled:boolean;requires_external:boolean;provider:string|null}|{kind:'llm_settings';settings:LlmSettings;runtime_ready:boolean;probing:boolean}|{kind:'llm_connection_probe';result:LlmProbeResult;elapsed_ms:number;configuration_revision:number}|{kind:'llm_probe_cancellation';requested:boolean}|{kind:'llm_probe_status';result:LlmProbeResult|null;configuration_revision:number;elapsed_ms?:number|null}|{kind:'pi_providers';catalog:PiProviderCatalog}|{kind:'pi_local_auth';auth:PiLocalAuthInfo}|{kind:'pi_cli_auth_imported';result:PiCliAuthImportResult}|{kind:'pi_oauth_status';status:PiOauthStatus}|{kind:'external_url_opened';opened:boolean};
type SelectionAction={kind:'get_agent_selection'}|{kind:'select_agent';expected_revision:number;backend:'builtin_pi'|ExternalBackend;candidate_sha256:string|null;reasoning?:string|null;provider?:string|null;model?:string|null};
type SelectionView={kind:'agent_selection';selection:AgentSelection;ready:boolean;switching:boolean;configuration_state:string;harness_prefs?:Record<string,HarnessTuningPref>};

export type ChatAgentAction =
  |SelectionAction|BuiltinAction|LlmAction
  |{kind:'get_external_agents'}|{kind:'scan_external_agents'}|{kind:'cancel_external_agent_scan'}
  |{kind:'launch_external_agent_reauth';agent_id:ExternalBackend}
  |{kind:'get_usage_telemetry';days?:number}
  |{kind:'chat_send';text:string;event_refs:string[]}|{kind:'chat_read';id:string}|{kind:'chat_close';id:string}|{kind:'chat_requery';id:string;expected_revision:number;project:string|null}
  |{kind:'set_agent_background';enabled:boolean;expected_policy:number}
  |{kind:'chat_send_with_inputs';text:string;event_refs:string[];input_ids:string[]}
  |{kind:'chat_send_with_history';text:string;event_refs:string[];input_ids:string[];history:ChatHistoryTurn[];session_id?:string}
  |{kind:'list_chat_sessions'}|{kind:'save_chat_session';session:SavedChatSession}|{kind:'delete_chat_session';session_id:string}
  |{kind:'get_agent_settings'}|{kind:'set_agent_settings';enabled:boolean;expected_policy:number}
  |{kind:'update_agent_budget';harness_id?:ExternalBackend|null;limit_tokens?:number|null;unlimited?:boolean|null;reset_period?:BudgetResetPeriod|null}
  |{kind:'reset_agent_budget';harness_id?:ExternalBackend|null}
  |{kind:'set_codex_execution_mode';mode:CodexExecutionMode}|{kind:'choose_codex_workspace'}|{kind:'clear_codex_workspace'}
  |{kind:'decide_codex_approval';id:string;request_id:string;approve:boolean};

export type ChatAgentView =
  |SelectionView|BuiltinView|LlmActionView
  |{kind:'external_agents';runtime_ready:boolean;scanning:boolean;snapshot:AgentDiscovery|null}
  |{kind:'external_agent_scan_cancellation';requested:boolean}
  |({kind:'external_agent_reauth_launched'}&ExternalAgentReauthResult)
  |{kind:'usage_telemetry';summary:UsageTelemetrySummary}
  |{kind:'chat_accepted';run_id:string}|{kind:'chat_message';message:ChatMessage}|{kind:'chat_closed';id:string;cleanup_pending:boolean}
  |{kind:'agent_settings';settings:AgentSettings}|{kind:'chat_sessions';sessions:SavedChatSession[]};

type LlmActionView = LlmView;

export async function launchExternalAgentReauth(agentId: ExternalBackend): Promise<ExternalAgentReauthResult> {
  const v = await rawInvokeRequest<ChatAgentView>({ kind: 'launch_external_agent_reauth', agent_id: agentId });
  if (v.kind !== 'external_agent_reauth_launched') throw new BridgeError('unexpected_view', '发起代理重新登录失败。');
  return { agent_id: v.agent_id, command: v.command, launched: v.launched, message: v.message };
}

export async function getUsageTelemetry(days?: number): Promise<UsageTelemetrySummary> {
  const v = await rawInvokeRequest<ChatAgentView>({ kind: 'get_usage_telemetry', days });
  if (v.kind !== 'usage_telemetry') throw new BridgeError('unexpected_view', '无法读取对话用量统计。');
  return v.summary;
}

export async function updateAgentBudget(input: UpdateAgentBudgetInput): Promise<AgentSettings> {
  const v = await rawInvokeRequest<ChatAgentView>({ kind: 'update_agent_budget', ...input });
  if (v.kind !== 'agent_settings') throw new BridgeError('unexpected_view', '更新本机调用额度失败。');
  return v.settings;
}

export async function resetAgentBudget(input?: { harness_id?: ExternalBackend | null }): Promise<AgentSettings> {
  const v = await rawInvokeRequest<ChatAgentView>({ kind: 'reset_agent_budget', harness_id: input?.harness_id ?? null });
  if (v.kind !== 'agent_settings') throw new BridgeError('unexpected_view', '清零本机调用计数失败。');
  return v.settings;
}
