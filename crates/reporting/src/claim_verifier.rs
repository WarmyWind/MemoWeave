//! Untrusted prose never inherits a factual verification badge from source IDs.
use crate::*;
use memoweave_memory::VerificationScope;
use memoweave_understanding::{Contribution, EvidenceLevel, WorkStage};
use std::collections::BTreeSet;

fn normalize_excerpt(raw: &str) -> String {
    // Collapse real newlines/tabs and any literal `\r`/`\n` sequences into single spaces
    // so excerpts read cleanly in UI, Markdown, and Word exports without raw `\n\n`.
    let unescaped = raw
        .replace("\\r\\n", " ")
        .replace("\\n", " ")
        .replace("\\r", " ")
        .replace("\\t", " ");
    let mut out = String::with_capacity(unescaped.len());
    let mut pending_space = false;
    for ch in unescaped.chars() {
        if ch.is_whitespace() || ch.is_control() {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            if ch == '"' {
                out.push('“');
            } else {
                out.push(ch);
            }
        }
    }
    out
}

pub fn canonical_claim(f: &EvidenceFact) -> ReportClaim {
    let stage = match f.stage {
        WorkStage::Mentioned => "提及",
        WorkStage::Assigned => "任务指派",
        WorkStage::Planned => "计划",
        WorkStage::Viewed => "查看",
        WorkStage::Editing => "编辑操作",
        WorkStage::ContentsChanged => "可见内容变更",
        WorkStage::ArtifactAvailable => "文件可用",
        WorkStage::DraftCreated => "初稿",
        WorkStage::SavedCopy => "文件已保存",
        WorkStage::SubmissionAttempted => "尝试提交",
        WorkStage::SubmissionFailed => "提交失败",
        WorkStage::Delivered => "交付",
        WorkStage::Accepted => "验收",
        WorkStage::UnknownResult => "结果未知",
        WorkStage::Cancelled => "取消",
    };
    let attribution = match f.contribution {
        Contribution::SelfAuthored => "本人制作",
        Contribution::AgentAssisted => "Agent辅助",
        Contribution::Collaborative => "协作参与",
        Contribution::ReviewedOthers => "查阅他人成果",
        Contribution::TeamOutcome => "团队成果（不计本人完成）",
        Contribution::Unknown => "贡献归属未知",
    };
    let authority = match f.level {
        EvidenceLevel::Reported => "记录提及（未核实实际状态）",
        EvidenceLevel::Observed => "观察到",
        EvidenceLevel::UserConfirmed => "当事人确认",
        EvidenceLevel::ToolVerified => "工具核验",
    };
    let mut uncertainty = vec![];
    if f.uncertain_period {
        uncertainty.push("发生区间跨越期间边界，不能确定计入期内");
    }
    if f.late_recorded {
        uncertainty.push(if f.after_period {
            "观察截至后补录"
        } else {
            "期后补录"
        });
    }
    if f.level == EvidenceLevel::Reported {
        uncertainty.push("仅有记载，不作为实际完成证明");
    }
    let quote = f
        .sources
        .iter()
        .filter_map(|s| s.exact_text.as_ref())
        .map(|q| format!("原始记载：\"{}\"", normalize_excerpt(q)))
        .collect::<Vec<_>>()
        .join("；");
    let fmt_mark = |mark: &memoweave_domain::TimeMark| -> String {
        let zone: chrono_tz::Tz = mark
            .original_timezone
            .parse()
            .unwrap_or(chrono_tz::Asia::Shanghai);
        mark.utc.with_timezone(&zone).format("%Y-%m-%d %H:%M").to_string()
    };
    let when = match &f.occurred {
        memoweave_domain::OccurrenceTime::Known { at } => fmt_mark(at),
        memoweave_domain::OccurrenceTime::Interval { range } => format!(
            "{} 至 {}",
            fmt_mark(&range.start),
            fmt_mark(&range.end)
        ),
        memoweave_domain::OccurrenceTime::Unknown { .. } => "发生时间待确认".into(),
    };
    ReportClaim {
        text: format!(
            "{when}；{authority}：{stage}；{attribution}；范围：{}。{quote}",
            f.extent
        ),
        fact_ids: vec![f.event_id],
        evidence_ids: f.sources.iter().map(|s| s.id.clone()).collect(),
        uncertainty: (!uncertainty.is_empty()).then(|| uncertainty.join("；")),
    }
}
pub fn verify_claim(sheet: &EvidenceSheet, claim: &ReportClaim) -> Result<(), ReportingError> {
    if claim.fact_ids.len() != 1 {
        return Err(ReportingError::Invalid);
    }
    let f = sheet
        .facts()
        .iter()
        .find(|f| f.event_id == claim.fact_ids[0])
        .ok_or(ReportingError::Invalid)?;
    let expected = canonical_claim(f);
    let ids: BTreeSet<_> = claim.evidence_ids.iter().collect();
    if claim.text != expected.text
        || claim.uncertainty != expected.uncertainty
        || ids.len() != claim.evidence_ids.len()
        || ids != expected.evidence_ids.iter().collect()
    {
        return Err(ReportingError::Invalid);
    }
    Ok(())
}
pub fn verified_personal_delivery(f: &EvidenceFact) -> bool {
    !f.uncertain_period
        && !f.after_period
        && f.actor.is_some()
        && matches!(
            f.contribution,
            Contribution::SelfAuthored | Contribution::AgentAssisted
        )
        && f.level == EvidenceLevel::ToolVerified
        && matches!(
            (&f.stage, &f.verification_scope),
            (
                WorkStage::Delivered,
                Some(VerificationScope::DeliveryReceipt)
            ) | (
                WorkStage::Accepted,
                Some(VerificationScope::AcceptanceReceipt)
            )
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_excerpt_removes_newlines_and_literal_escapes() {
        let raw = "# 标题\n\n- 参会：陈明远\r\n- 备注：\"已确认\"\\n\\n尾行";
        let clean = normalize_excerpt(raw);
        assert!(!clean.contains('\n'));
        assert!(!clean.contains('\r'));
        assert!(!clean.contains("\\n"));
        assert_eq!(clean, "# 标题 - 参会：陈明远 - 备注：“已确认“ 尾行");
    }
}
