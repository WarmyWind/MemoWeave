//! Agent proposes ordering; Core owns factual text and reproducible calculations.
use crate::{claim_verifier::*, *};
use memoweave_domain::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportPlan {
    pub ordered_facts: Vec<EntityId>,
}
impl ReportPlan {
    pub fn chronological(sheet: &EvidenceSheet) -> Self {
        let mut facts: Vec<_> = sheet.facts().iter().collect();
        facts.sort_by_key(|f| {
            let time = match &f.occurred {
                OccurrenceTime::Known { at } => at.utc,
                OccurrenceTime::Interval { range } => range.start.utc,
                OccurrenceTime::Unknown { .. } => f.known_at.utc,
            };
            (time, f.event_id)
        });
        Self {
            ordered_facts: facts.iter().map(|f| f.event_id).collect(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RecordCount {
    pub name: String,
    pub value: usize,
    pub unit: String,
    pub operands: Vec<EntityId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GeneratedReport {
    pub ast: ReportAst,
    pub claims: Vec<ReportClaim>,
    pub calculations: Vec<RecordCount>,
    pub sheet_sha256: String,
}
impl ReportEngine {
    pub fn generate(
        &self,
        sheet: &EvidenceSheet,
        plan: &ReportPlan,
    ) -> Result<GeneratedReport, ReportingError> {
        self.check(sheet)?;
        let expected: BTreeSet<_> = sheet.facts().iter().map(|f| f.event_id).collect();
        let actual: BTreeSet<_> = plan.ordered_facts.iter().copied().collect();
        if actual != expected || actual.len() != plan.ordered_facts.len() {
            return Err(ReportingError::Invalid);
        }
        let mut source_index = BTreeMap::new();
        let by_id: BTreeMap<_, _> = sheet.facts().iter().map(|f| (f.event_id, f)).collect();
        let mut groups: BTreeMap<String, Vec<ReportClaim>> = BTreeMap::new();
        let mut claims = vec![];
        let mut later = vec![];
        for id in &plan.ordered_facts {
            let f = by_id[id];
            let group = if let Some(thread) = f.thread_id {
                format!("工作线 {thread}")
            } else if let Some(object) = &f.object {
                format!("工作对象 {}", object.entity_id)
            } else if matches!(f.occurred, OccurrenceTime::Unknown { .. }) {
                "待确认发生时间的本期资料".into()
            } else {
                "本期工作记录".into()
            };
            let claim = canonical_claim(f);
            verify_claim(sheet, &claim)?;
            for s in &f.sources {
                source_index.insert(
                    s.id.clone(),
                    SourceLabel {
                        id: s.id.clone(),
                        label: format!(
                            "来源 {}；文字依据{}；原音{}；图像{}",
                            s.reference.source.idempotency_key(),
                            if s.exact_text.is_some() {
                                "可用"
                            } else {
                                "无"
                            },
                            if s.can_play_audio {
                                "可用"
                            } else {
                                "不可用"
                            },
                            if s.can_view_image {
                                "可用"
                            } else {
                                "不可用"
                            }
                        ),
                    },
                );
            }
            if f.after_period {
                later.push(claim.clone());
            } else {
                groups.entry(group).or_default().push(claim.clone());
            }
            claims.push(claim);
        }
        let in_period: Vec<_> = plan
            .ordered_facts
            .iter()
            .copied()
            .filter(|id| !by_id[id].after_period)
            .collect();
        let calculations = vec![
            RecordCount {
                name: "本期间可读事实记录".into(),
                value: in_period.len(),
                unit: "条记录".into(),
                operands: in_period,
            },
            RecordCount {
                name: "工具核验的个人交付或验收记录".into(),
                value: sheet
                    .facts()
                    .iter()
                    .filter(|f| verified_personal_delivery(f))
                    .count(),
                unit: "条记录".into(),
                operands: sheet
                    .facts()
                    .iter()
                    .filter(|f| verified_personal_delivery(f))
                    .map(|f| f.event_id)
                    .collect(),
            },
        ];
fn format_local_time(at: &TimeMark, zone: &chrono_tz::Tz) -> String {
    at.utc
        .with_timezone(zone)
        .format("%Y年%m月%d日 %H:%M")
        .to_string()
}

fn format_local_date(at: &TimeMark, zone: &chrono_tz::Tz) -> String {
    at.utc
        .with_timezone(zone)
        .format("%Y年%m月%d日")
        .to_string()
}

fn format_gap_item(code: &str, description: &str) -> String {
    let is_raw_code = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    match code {
        "period_capture_unverified" => format!("采集覆盖说明：{description}"),
        "after_period_coverage_gap" => format!("期外记录说明：{description}"),
        "unknown_occurrence_time" | "unknown_original_occurrence" => {
            if is_raw_code(description) {
                "发生时间待确认：存在原始业务发生时间未标注的导入或补充资料，请在核对后确认归属日期。".into()
            } else {
                format!("发生时间说明：{description}")
            }
        }
        "occurrence_interval_overlaps_period" => {
            if is_raw_code(description) {
                "跨边界记录说明：部分记录的发生时间跨过本期边界，请在核对后确认是否计入本期。".into()
            } else {
                format!("跨边界记录说明：{description}")
            }
        }
        "captured_event_currently_unavailable" | "earlier_page_event_currently_unavailable" => {
            "记录状态说明：部分早期记录当前暂不可读取或已被调整，未计入本期正文。".into()
        }
        _ if is_raw_code(description) => {
            "记录核对说明：部分关联记录因权限或状态变化暂未纳入本期统计。".into()
        }
        _ => description.to_owned(),
    }
}

        let zone: chrono_tz::Tz = sheet
            .spec()
            .timezone
            .parse()
            .unwrap_or(chrono_tz::Asia::Shanghai);
        let period_start_str = format_local_date(&sheet.spec().period.start, &zone);
        let period_end_inclusive = TimeMark {
            utc: sheet.spec().period.end.utc - chrono::Duration::seconds(1),
            original_timezone: sheet.spec().period.end.original_timezone.clone(),
            uncertainty_ms: 0,
        };
        let period_end_str = format_local_date(&period_end_inclusive, &zone);
        let knowledge_str = format_local_time(&sheet.spec().knowledge_as_of, &zone);
        let mut blocks = vec![ReportBlock::Paragraph {
            text: format!(
                "汇报期间：{} 至 {}（{}）；统计截至 {}。已核对 {} 条记录（其中发生时间待确认 {} 条）。本稿仅覆盖已保存并授权的工作记录，不代表期间内全部工作已被完整采集。",
                period_start_str,
                period_end_str,
                sheet.spec().timezone,
                knowledge_str,
                sheet.candidate_count() + sheet.unknown_occurrence_count(),
                sheet.unknown_occurrence_count()
            ),
            sources: vec![],
        }];
        for c in &calculations {
            blocks.push(ReportBlock::Paragraph {
                text: format!("{}：{}{}。", c.name, c.value, c.unit),
                sources: c
                    .operands
                    .iter()
                    .flat_map(|id| by_id[id].sources.iter().map(|s| s.id.clone()))
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            });
        }
        blocks.push(ReportBlock::Paragraph {
            text: "统计按已核对工作事件去重，不代表全部完成事项。".into(),
            sources: vec![],
        });
        for (group, items) in groups {
            blocks.push(ReportBlock::Heading {
                level: 2,
                text: group,
            });
            blocks.extend(items.into_iter().map(claim_paragraph));
        }
        if sheet.spec().business_as_of.utc > sheet.spec().period.end.utc {
            blocks.push(ReportBlock::Heading {
                level: 2,
                text: "期外相关进展".into(),
            });
            blocks.push(ReportBlock::Paragraph {
                text: format!(
                    "所见进展截至 {}，本节单列。",
                    format_local_time(&sheet.spec().business_as_of, &zone)
                ),
                sources: vec![],
            });
            if later.is_empty() {
                blocks.push(ReportBlock::Paragraph {
                    text: "暂无可核对的期外相关记录。".into(),
                    sources: vec![],
                });
            }
            blocks.extend(later.into_iter().map(claim_paragraph));
        }
        blocks.push(ReportBlock::Heading {
            level: 2,
            text: "记录缺口与待确认事项".into(),
        });
        let gap_items: Vec<String> = if sheet.gaps().is_empty() {
            vec!["本次核对未发现读取缺口；仍不等于期间内所有工作均已采集。".into()]
        } else {
            let mut seen_gaps = BTreeSet::new();
            let mut out = Vec::new();
            for g in sheet.gaps() {
                let text = format_gap_item(&g.code, &g.description);
                if seen_gaps.insert(text.clone()) {
                    out.push(text);
                }
            }
            out
        };
        blocks.push(ReportBlock::List {
            items: gap_items,
            sources: vec![],
        });
        let ast = ReportAst {
            schema_version: 1,
            title: "工作汇报事实稿".into(),
            blocks,
            source_index: source_index.into_values().collect(),
        };
        ast.validate().map_err(|_| ReportingError::Incomplete)?;
        let report = GeneratedReport {
            ast,
            claims,
            calculations,
            sheet_sha256: sheet.sha256()?,
        };
        self.check(sheet)?;
        Ok(report)
    }
}

fn claim_paragraph(claim: ReportClaim) -> ReportBlock {
    let text = match claim.uncertainty {
        Some(uncertainty) => format!("{}；待确认：{uncertainty}", claim.text),
        None => claim.text,
    };
    ReportBlock::Paragraph {
        text,
        sources: claim.evidence_ids,
    }
}
