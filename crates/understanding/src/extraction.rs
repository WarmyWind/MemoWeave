//! Local model proposals plus literal evidence, roles and calendar validation.
use crate::{association::*, *};
use memoweave_domain::{calendar::*, *};
use memoweave_ingestion::*;
use memoweave_memory::{EntityKind, MemoryRepository};
use memoweave_model_gateway::*;
use memoweave_policy::UseScope;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;
use std::sync::LazyLock;

static SEPARATE_OUTPUT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:[，,；;。]\s*)?(?:(?:并|再|还|且)\s*)?(?:另做|另写|另外(?:做|写|准备|整理)|单独(?:写|做|整理|制作)|另行(?:制作|准备))").unwrap()
});
static EXTERNAL_TRIGGER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"如果|假如|倘若|一旦|只有.{0,80}才|(?:等待|等|待).{0,64}(?:到账|审批|通过|获批|确认|批复|通知|结果).{0,16}(?:再|后|，|,|；|;|$)").unwrap()
});
static PLANNING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:我|本人).{0,8}(?:打算|计划|准备考虑)|(?:先|暂时|目前|现在).{0,6}(?:计划|预案|打算)|(?:尚未|还没|没有).{0,8}(?:决定|确定|正式交办)").unwrap()
});
static TIME_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[年月日号周星期点时分]|今天|明天|后天|今晚|明早|月底|月末|下班|尽快|有空|适时|审批|获批|期限|截止|交期").unwrap()
});
static QUOTED_LISTENER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:对|向)(?P<name>[^，。；“”"：:\s]{1,20})(?:说|交代|表示)[：:\s]*[“"](?P<body>[^”"]+)[”"]"#).unwrap()
});
static UNBOUND_OR_EXAMPLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:示例|范文|模板|教程).{0,24}(?:写着|写道|说|例如|如下)|(?:没有|未知|未明确).{0,8}(?:当前交办人|执行人|负责人)|(?:只是|仅仅).{0,6}(?:引用|示例|举例|旁听)").unwrap()
});
static CHANGE_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:只|仅).{0,6}(?:更新|调整|修改|变更).{0,6}(?:负责人|执行人|交期|期限)|(?:负责人|执行人).{0,6}(?:改为|改成|换成|变更为)|从.{0,12}(?:转给|移交给)").unwrap()
});

fn parenthetical_without_deadline_cue(text: &str, needle: &str) -> bool {
    let Some(at) = text.find(needle) else {
        return false;
    };
    let prefix = &text[..at];
    let open = prefix.rfind(['（', '(']);
    let close = prefix.rfind(['）', ')']);
    open.is_some_and(|o| {
        close.is_none_or(|c| o > c)
            && text[at..].contains(['）', ')'])
            && !["交期", "截止", "期限", "交付时间", "提交时间"]
                .iter()
                .any(|cue| {
                    prefix[..o]
                        .rsplit(['，', '。', '；', ',', ';'])
                        .next()
                        .unwrap_or("")
                        .contains(cue)
                })
    })
}

fn conflicting_explicit_owner(text: &str, raw_owner: &str, catalog: &CatalogSnapshot) -> bool {
    catalog
        .names_in(text, EntityKind::Person)
        .iter()
        .any(|name| {
            name != raw_owner
                && [
                    format!("交给{name}负责"),
                    format!("由{name}负责"),
                    format!("{name}来负责"),
                ]
                .iter()
                .any(|pattern| {
                    text.match_indices(pattern).any(|(at, _)| {
                        !["不是", "并非", "不", "不要"]
                            .iter()
                            .any(|neg| text[..at].ends_with(neg))
                    })
                })
        })
}

fn split_outputs(raw: RawExtraction, text: &str) -> RawExtraction {
    if raw.intent != ExtractionIntent::Assignment || raw.tasks.len() != 1 {
        return raw;
    }
    if ["同一份", "同一个", "同一张"]
        .iter()
        .any(|s| text.contains(s))
    {
        return raw;
    }
    let matches: Vec<_> = SEPARATE_OUTPUT.find_iter(text).collect();
    if matches.is_empty() || matches.len() > 3 {
        return raw;
    }
    let Some(first) = raw.tasks.first() else {
        return raw;
    };
    let mut output = vec![];
    let mut start = 0;
    for boundary in matches
        .iter()
        .map(|m| m.start())
        .chain(std::iter::once(text.len()))
    {
        let phrase =
            text[start..boundary].trim_matches(['“', '”', '，', ',', '；', ';', '。', ' ']);
        if !phrase.is_empty() {
            let mut item = first.clone();
            item.goal_quote = phrase.into();
            item.quote = text.into();
            item.project_quote = String::new();
            output.push(item);
        }
        start = boundary;
    }
    RawExtraction {
        intent: raw.intent,
        tasks: output,
    }
}

fn direct_implicit_listener(text: &str) -> bool {
    let text = text.trim_matches(['“', '”', '"', ' ']);
    text.starts_with("把")
        || text.starts_with("请把")
        || text.starts_with("麻烦把")
        || ["明天把", "今天把", "后天把"]
            .iter()
            .any(|s| text.contains(s))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionIntent {
    Assignment,
    Conditional,
    SelfPlan,
    ReviseDue,
    Correction,
    Cancel,
    None,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawTaskMention {
    pub quote: String,
    pub goal_quote: String,
    pub assignee_quote: String,
    pub due_quote: String,
    pub condition_quote: String,
    pub recipient_quote: String,
    pub project_quote: String,
    pub requirements_quote: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawExtraction {
    pub intent: ExtractionIntent,
    pub tasks: Vec<RawTaskMention>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExistingTaskHint {
    pub task_id: EntityId,
    pub project: Option<EntityId>,
    pub description: String,
    pub evidence: Vec<EvidenceRef>,
    pub manual_due_protected: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionContext {
    pub current_user: EntityId,
    pub speaker: Option<EntityId>,
    pub listener: Option<EntityId>,
    pub current_project: Option<EntityId>,
    pub catalog_ids: Vec<EntityId>,
    pub context_evidence: Vec<EvidenceRef>,
    pub existing_tasks: Vec<ExistingTaskHint>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionRequest {
    pub operation_id: JobId,
    pub primary: EvidenceRef,
    pub use_scope: UseScope,
    pub context: ExtractionContext,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiteralField {
    pub text: String,
    pub evidence: EvidenceRef,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskDisposition {
    Create,
    Review,
    OtherPerson,
    ReviseExisting,
    CorrectExisting,
    CancelExisting,
    NoTask,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskExtractionProposal {
    pub ordinal: u32,
    pub disposition: TaskDisposition,
    pub intent: ExtractionIntent,
    pub goal: LiteralField,
    pub quote: LiteralField,
    pub assignee: EntityResolution,
    pub requester: EntityResolution,
    pub project: EntityResolution,
    pub due_original: Option<LiteralField>,
    pub due: CalendarResolution,
    pub condition: Option<LiteralField>,
    pub recipient: EntityResolution,
    pub requirements: Option<LiteralField>,
    pub context_dependencies: Vec<EvidenceRef>,
    pub existing_task_candidates: Vec<EntityId>,
    pub review_reasons: Vec<String>,
    pub auto_complete: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionResult {
    pub operation_id: JobId,
    pub model_identity: String,
    pub input: EvidenceRef,
    pub proposals: Vec<TaskExtractionProposal>,
    pub catalog_revisions: Vec<RevisionRef>,
    pub processing_epochs: Epochs,
    pub use_scope: UseScope,
}
pub type ExtractionGate = Arc<dyn Fn(&ExtractionRequest) -> bool + Send + Sync>;
/// Background import is not an explicit present-day assignment. OPS selects
/// this conservative adoption mode; it cannot promote a model interpretation.
pub fn require_background_review(result: &mut ExtractionResult) {
    for p in &mut result.proposals {
        if p.disposition == TaskDisposition::Create {
            p.disposition = TaskDisposition::Review;
            p.review_reasons
                .push("background_import_needs_current_assignment_confirmation".into());
        }
    }
}
pub struct AssignmentExtractor {
    provider: Arc<dyn ModelProvider>,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    gate: ExtractionGate,
}
impl AssignmentExtractor {
    pub fn new(
        provider: Arc<dyn ModelProvider>,
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        gate: ExtractionGate,
    ) -> Result<Self, UnderstandingError> {
        if provider.capability() != Capability::StructuredGeneration {
            return Err(UnderstandingError::Invalid);
        }
        Ok(Self {
            provider,
            sources,
            memory,
            gate,
        })
    }
    fn live(&self, request: &ExtractionRequest) -> bool {
        (self.gate)(request)
            && self
                .sources
                .resolve(&request.primary, &request.use_scope)
                .is_ok_and(|r| r.current_revision == request.primary.source_revision)
            && request
                .context
                .context_evidence
                .iter()
                .chain(
                    request
                        .context
                        .existing_tasks
                        .iter()
                        .flat_map(|t| t.evidence.iter()),
                )
                .all(|e| {
                    self.sources
                        .resolve(e, &request.use_scope)
                        .is_ok_and(|r| r.current_revision == e.source_revision)
                })
    }
    pub fn extract(
        &self,
        request: ExtractionRequest,
    ) -> Result<ExtractionResult, UnderstandingError> {
        self.extract_with_warnings(request)
            .map(|(result, _)| result)
    }
    pub fn extract_with_warnings(
        &self,
        request: ExtractionRequest,
    ) -> Result<(ExtractionResult, Vec<String>), UnderstandingError> {
        if request.context.existing_tasks.len() > 32
            || request.context.context_evidence.len() > 128
            || ((request.context.speaker.is_some()
                || request.context.listener.is_some()
                || request.context.current_project.is_some())
                && request.context.context_evidence.is_empty())
            || !self.live(&request)
        {
            return Err(UnderstandingError::Unavailable);
        }
        let resolved = self
            .sources
            .resolve(&request.primary, &request.use_scope)
            .map_err(|_| UnderstandingError::Unavailable)?;
        let text = resolved.exact_text.ok_or(UnderstandingError::Invalid)?;
        if text.len() > 12000 {
            return Err(UnderstandingError::Invalid);
        }
        let source = self
            .sources
            .current(&request.primary.source, &request.use_scope)
            .map_err(|_| UnderstandingError::Unavailable)?;
        let catalog = CatalogSnapshot::read(&self.memory, &request.context.catalog_ids)?;
        if [
            Some(request.context.current_user),
            request.context.speaker,
            request.context.listener,
        ]
        .into_iter()
        .flatten()
        .any(|id| {
            !catalog
                .entries
                .iter()
                .any(|e| e.entity.id == id && e.entity.kind == EntityKind::Person)
        }) || request.context.current_project.is_some_and(|id| {
            !catalog
                .entries
                .iter()
                .any(|e| e.entity.id == id && e.entity.kind == EntityKind::Project)
        }) {
            return Err(UnderstandingError::Unavailable);
        }
        let name = |id: Option<EntityId>| {
            id.and_then(|id| {
                catalog
                    .entries
                    .iter()
                    .find(|e| e.entity.id == id)
                    .map(|e| e.entity.name.clone())
            })
            .unwrap_or_else(|| "未知".into())
        };
        let model_text = format!(
            "{}{}",
            include_str!("../../../specs/understanding/extraction-prompt.txt"),
            json!({"source_text":text,"context":{"speaker_name":name(request.context.speaker),"listener_name":name(request.context.listener),"has_existing_task":!request.context.existing_tasks.is_empty(),"existing_task_description":request.context.existing_tasks.iter().map(|t|t.description.as_str()).collect::<Vec<_>>()},"occurred":resolved.time.occurred,"source_timezone":source.time.captured_at.original_timezone})
        );
        let inference = InferenceRequest {
            schema_version: 1,
            request_id: request.operation_id,
            capability: Capability::StructuredGeneration,
            model_identity: self.provider.model_identity().into(),
            input_revision: request.primary.source_revision.clone(),
            source: request.primary.source.clone(),
            epochs: self
                .provider
                .request_epochs(request.operation_id, &source.epochs),
            use_scope: request.use_scope.clone(),
            input: InferenceInput::StructuredText {
                text: model_text,
                output_schema: serde_json::from_str(include_str!(
                    "../../../specs/understanding/extraction-model.schema.json"
                ))
                .unwrap(),
            },
        };
        let result = self
            .provider
            .infer(&inference)
            .map_err(|failure| match failure {
                InferenceError::Cancelled => UnderstandingError::Unavailable,
                InferenceError::Provider(reason) => UnderstandingError::ProviderFailed(reason),
                _ => UnderstandingError::InferenceFailed,
            })?;
        if result.request_id != inference.request_id
            || result.model_identity != inference.model_identity
            || result.input_revision != inference.input_revision
            || result.epochs != inference.epochs
            || result.use_scope != inference.use_scope
            || !self.live(&request)
            || !catalog.still_current(&self.memory)
        {
            return Err(UnderstandingError::Unavailable);
        }
        let warnings = result.warnings;
        let InferenceOutput::StructuredGeneration { data } = result.output else {
            return Err(UnderstandingError::Invalid);
        };
        let raw: RawExtraction =
            serde_json::from_value(data).map_err(|_| UnderstandingError::Invalid)?;
        let proposals = validate_extraction(&request, &source, &text, raw, &catalog)?;
        if !self.live(&request) || !catalog.still_current(&self.memory) {
            return Err(UnderstandingError::Unavailable);
        }
        Ok((
            ExtractionResult {
                operation_id: request.operation_id,
                model_identity: inference.model_identity,
                input: request.primary,
                proposals,
                catalog_revisions: catalog.revisions(),
                processing_epochs: inference.epochs,
                use_scope: request.use_scope,
            },
            warnings,
        ))
    }
}

pub fn literal_field(parent: &EvidenceRef, text: &str, needle: &str) -> Option<LiteralField> {
    if needle.trim().is_empty() {
        return None;
    }
    let EvidenceLocator::Text {
        unit, start_char, ..
    } = &parent.locator
    else {
        return None;
    };
    let start = text.find(needle)?;
    let from = start_char.checked_add(text[..start].chars().count() as u32)?;
    let to = from.checked_add(needle.chars().count() as u32)?;
    Some(LiteralField {
        text: needle.into(),
        evidence: EvidenceRef {
            source: parent.source.clone(),
            source_revision: parent.source_revision.clone(),
            locator: EvidenceLocator::Text {
                unit: unit.clone(),
                start_char: from,
                end_char: to,
            },
        },
    })
}
pub fn validate_extraction(
    request: &ExtractionRequest,
    source: &SourceRecord,
    text: &str,
    raw: RawExtraction,
    catalog: &CatalogSnapshot,
) -> Result<Vec<TaskExtractionProposal>, UnderstandingError> {
    if raw.tasks.len() > 8 {
        return Err(UnderstandingError::Invalid);
    }
    if raw.intent == ExtractionIntent::None {
        return Ok(vec![]);
    }
    let raw = split_outputs(raw, text);
    let mut proposals = vec![];
    for mention in raw.tasks {
        let mut reasons = vec![];
        let quote = literal_field(&request.primary, text, &mention.quote)
            .or_else(|| {
                literal_field(
                    &request.primary,
                    text,
                    mention.quote.trim_matches(['“', '”', '"']),
                )
            })
            .unwrap_or_else(|| {
                reasons.push("model_quote_not_exact".into());
                LiteralField {
                    text: text.into(),
                    evidence: request.primary.clone(),
                }
            });
        let goal = if ["同一份", "同一个", "同一张"]
            .iter()
            .any(|s| quote.text.contains(s))
        {
            quote.clone()
        } else {
            literal_field(&quote.evidence, &quote.text, &mention.goal_quote).unwrap_or_else(|| {
                reasons.push("goal_kept_as_original_quote".into());
                quote.clone()
            })
        };
        let project = catalog.project(
            &goal.text,
            &mention.project_quote,
            request.context.current_project,
        );
        let assignee_raw = literal_field(&quote.evidence, &quote.text, &mention.assignee_quote)
            .map(|f| f.text)
            .unwrap_or_default();
        let mut assignee = catalog.person(
            &assignee_raw,
            request.context.speaker,
            request.context.listener,
            project.selected,
        );
        if assignee.selected.is_none()
            && assignee.candidates.is_empty()
            && direct_implicit_listener(&quote.text)
        {
            assignee = EntityResolution {
                selected: request.context.listener,
                candidates: request.context.listener.into_iter().collect(),
                literal: None,
                basis: "core_bound_listener_for_direct_imperative".into(),
            };
        }
        let requester = EntityResolution {
            selected: request.context.speaker,
            candidates: request.context.speaker.into_iter().collect(),
            literal: None,
            basis: "core_bound_speaker_not_device_owner".into(),
        };
        let due_original =
            literal_field(&quote.evidence, &quote.text, &mention.due_quote).filter(|f| {
                TIME_WORD.is_match(&f.text)
                    && !parenthetical_without_deadline_cue(&quote.text, &f.text)
            });
        let timezone = match &source.time.occurred {
            OccurrenceTime::Known { at } => at.original_timezone.as_str(),
            OccurrenceTime::Interval { range } => range.start.original_timezone.as_str(),
            _ => source.time.captured_at.original_timezone.as_str(),
        };
        let due = due_original.as_ref().map_or(
            CalendarResolution::Unknown {
                reason: "not_stated".into(),
            },
            |f| resolve_calendar(&f.text, &source.time.occurred, timezone),
        );
        let condition = if EXTERNAL_TRIGGER.is_match(&mention.condition_quote) {
            literal_field(&quote.evidence, &quote.text, &mention.condition_quote)
        } else {
            None
        };
        let recipient =
            if literal_field(&quote.evidence, &quote.text, &mention.recipient_quote).is_some() {
                catalog.person(
                    &mention.recipient_quote,
                    request.context.speaker,
                    request.context.listener,
                    project.selected,
                )
            } else {
                EntityResolution::unknown("recipient_unknown")
            };
        // Keep the whole original instruction as the lossless requirements
        // witness. The model's selected fragment is not an exhaustive checklist.
        let requirements = Some(quote.clone());
        let mut disposition = match raw.intent {
            ExtractionIntent::Assignment => TaskDisposition::Create,
            ExtractionIntent::ReviseDue => TaskDisposition::ReviseExisting,
            ExtractionIntent::Correction => TaskDisposition::CorrectExisting,
            ExtractionIntent::Cancel => TaskDisposition::CancelExisting,
            _ => TaskDisposition::Review,
        };
        if matches!(
            disposition,
            TaskDisposition::Create | TaskDisposition::Review
        ) && assignee.selected != Some(request.context.current_user)
        {
            disposition = if assignee.selected.is_some() {
                TaskDisposition::OtherPerson
            } else {
                TaskDisposition::Review
            };
            reasons.push("assignee_not_uniquely_current_user".into());
        }
        if disposition == TaskDisposition::Create
            && conflicting_explicit_owner(&quote.text, &assignee_raw, catalog)
        {
            disposition = TaskDisposition::Review;
            reasons.push("explicit_owner_conflicts_with_model_role".into());
        }
        if disposition == TaskDisposition::Create
            && QUOTED_LISTENER.captures_iter(text).any(|frame| {
                let body = &frame["body"];
                (body.contains(&goal.text) || quote.text.contains(body))
                    && catalog
                        .person(&frame["name"], None, None, project.selected)
                        .selected
                        != request.context.listener
            })
        {
            disposition = TaskDisposition::Review;
            reasons.push("quoted_addressee_differs_from_current_listener".into());
        }
        if disposition == TaskDisposition::Create && UNBOUND_OR_EXAMPLE.is_match(text) {
            disposition = TaskDisposition::Review;
            reasons.push("example_or_unbound_instruction".into());
        }
        if disposition == TaskDisposition::Create && CHANGE_ONLY.is_match(text) {
            disposition = TaskDisposition::Review;
            reasons.push("change_to_existing_task_is_not_new_assignment".into());
        }
        if project.candidates.len() > 1 {
            disposition = TaskDisposition::Review;
            reasons.push("project_ambiguous".into());
        }
        if condition.is_some()
            || raw.intent == ExtractionIntent::Conditional
            || raw.intent == ExtractionIntent::SelfPlan
        {
            disposition = TaskDisposition::Review;
            reasons.push("condition_or_plan_needs_review".into());
        }
        if PLANNING.is_match(text) || EXTERNAL_TRIGGER.is_match(text) {
            disposition = TaskDisposition::Review;
            reasons.push("unmet_or_planned_context".into());
        }
        if source.purpose == ImportPurpose::Template
            || (matches!(
                disposition,
                TaskDisposition::Create | TaskDisposition::Review | TaskDisposition::OtherPerson
            ) && ["不用你", "没让你", "不是交办", "不是新的交办"]
                .iter()
                .any(|s| text.contains(s)))
        {
            disposition = TaskDisposition::NoTask;
            reasons.push("template_negated_or_retracted".into());
        }
        if disposition != TaskDisposition::NoTask
            && matches!(source.time.occurred, OccurrenceTime::Unknown { .. })
            && due_original.is_some()
        {
            disposition = TaskDisposition::Review;
            reasons.push("unknown_original_time".into());
        }
        if !reasons.is_empty() && reasons.iter().any(|r| r == "model_quote_not_exact") {
            disposition = TaskDisposition::Review;
        }
        let existing_task_candidates = request
            .context
            .existing_tasks
            .iter()
            .filter(|t| t.project.is_none_or(|p| project.selected == Some(p)))
            .map(|t| t.task_id)
            .collect::<Vec<_>>();
        if matches!(
            disposition,
            TaskDisposition::ReviseExisting
                | TaskDisposition::CorrectExisting
                | TaskDisposition::CancelExisting
        ) && existing_task_candidates.len() != 1
        {
            disposition = TaskDisposition::Review;
            reasons.push("existing_task_not_unique".into());
        }
        if matches!(disposition, TaskDisposition::Create)
            && ["撤回", "不要再新建", "不是新增任务", "不是新的任务"]
                .iter()
                .any(|s| text.contains(s))
        {
            disposition = TaskDisposition::Review;
            reasons.push("existing_task_retraction_or_reminder_not_new".into());
        }
        if matches!(disposition, TaskDisposition::ReviseExisting)
            && request
                .context
                .existing_tasks
                .iter()
                .any(|t| existing_task_candidates.contains(&t.task_id) && t.manual_due_protected)
        {
            disposition = TaskDisposition::Review;
            reasons.push("manual_due_requires_explicit_revision".into());
        }
        let dependencies = request
            .context
            .context_evidence
            .iter()
            .chain(
                request
                    .context
                    .existing_tasks
                    .iter()
                    .flat_map(|t| t.evidence.iter()),
            )
            .cloned()
            .collect();
        proposals.push(TaskExtractionProposal {
            ordinal: proposals.len() as u32,
            disposition,
            intent: raw.intent.clone(),
            goal,
            quote,
            assignee,
            requester,
            project,
            due_original,
            due,
            condition,
            recipient,
            requirements,
            context_dependencies: dependencies,
            existing_task_candidates,
            review_reasons: reasons,
            auto_complete: false,
        });
    }
    Ok(proposals)
}
