type Revision = {entity_id: string; revision_id: string; number: number};
type Time = {utc: string; original_timezone: string};
export type ReportPeriod = {start: Time; end: Time};
export type ReportStatus = 'verified_from_basis' | 'needs_recheck' | 'source_withdrawn';
export type ReportExportFormat = 'markdown' | 'docx';
export type ReportBlock =
  | {kind: 'heading'; level: number; text: string}
  | {kind: 'paragraph'; text: string; sources: string[]}
  | {kind: 'list'; items: string[]; sources: string[]}
  | {kind: 'table'; headers: string[]; rows: string[][]; sources: string[]};
export type ReportSource = {id: string; label: string; quote: string | null; event: string | null};
export type ReportRow = {id: string; title: string; period: ReportPeriod | null; project?: string; revision: number; status: ReportStatus; archived?: boolean};

export interface ReportReader {
  body: Revision;
  title: string;
  status: ReportStatus;
  edited: boolean;
  newer_basis: Revision | null;
  coverage: {
    period: ReportPeriod;
    project?: string;
    timezone: string;
    knowledge_as_of: Time;
    business_as_of: Time;
    candidate_count: number;
    unknown_occurrence_count: number;
  } | null;
  blocks: ReportBlock[];
  sources: ReportSource[];
  markdown_revision: number | null;
  docx_revision: number | null;
  policy_revision: number;
}

export type ReportAction =
  | {kind: 'list_work_reports'; after: string | null}
  | {kind: 'read_work_report'; report: string}
  | {kind: 'create_previous_month_report'; expected_policy: number}
  | {kind: 'create_scoped_work_report'; start: string; end: string; project: string | null; expected_policy: number}
  | {kind: 'refresh_report_basis'; report: string; expected_policy: number}
  | {kind: 'apply_report_basis'; body: Revision; basis: Revision; expected_policy: number}
  | {kind: 'edit_report_text'; body: Revision; block: number; text: string; expected_policy: number}
  | {kind: 'export_work_report'; body: Revision; format: ReportExportFormat; expected_policy: number}
  | {kind: 'delete_work_report'; report: string}
  | {kind: 'archive_work_report'; report: string; archived: boolean};

export type ReportCatalogue = {kind: 'work_reports'; reports: ReportRow[]; next: string | null; policy_revision: number};
export type ReportView = ReportCatalogue | {kind: 'work_report'; report: ReportReader}
  | {kind: 'work_report_exported'; report: ReportReader; filename: string}
  | {kind: 'work_report_mutated'; report: string; deleted: boolean; archived: boolean};
