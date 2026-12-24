import type {CaptureControlStatus,DetailPerson,QueueView,VoiceProfile} from '../../bridge';
import type {ReportReader} from '../reports/contracts';
import type {SettingsTarget} from '../settings/SettingsWorkspace';

export type SpeakerReviewTarget = {episode:string;label:string;version:string;segment:string};
export type WorkspaceScope = {
 kind:'report_scope';start:string|null;end:string|null;project_query:string;projects:DetailPerson[];all_projects:boolean;expected_policy:number;skill:string;
};
export type WorkspaceRoute = {kind:'unhandled'}
 | {kind:'settings';target:SettingsTarget}
 | {kind:'audio_capture_settings'}
 | WorkspaceScope
 | {kind:'speaker_review';name:string;episodes:SpeakerReviewTarget[]};
export type PersonRelationship = {node:string;kind:string;label:string;relation:string;status:string};
export type PersonDirectoryEntry = {
 node:string;person:string|null;name:string;addresses:string[];identity:string|null;project_role:string|null;
 evidence:string|null;voice:string;voice_revision:VoiceProfile['revision']|null;links:PersonRelationship[];
};
export type WorkspaceAction = {kind:'run_workspace_command';text:string;event:string|null}
 | {kind:'list_people';event:string|null;after:string|null;query:string};
export type WorkspaceView = {kind:'workspace_route';route:WorkspaceRoute}
 | {kind:'person_directory';items:PersonDirectoryEntry[];next:string|null;truncated:boolean};
export type WorkspaceResult = Extract<WorkspaceView,{kind:'workspace_route'}>
 | {kind:'capture_control';control:CaptureControlStatus}
 | {kind:'work_report';report:ReportReader}
 | QueueView;
