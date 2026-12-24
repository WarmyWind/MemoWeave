//! Text candidates retain the literal evidence range. They never bind a speaker or register a voice.

const MAX_CANDIDATES: usize = 24;
const MAX_EXCERPT_CHARS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonMention {
    pub name: String,
    pub address: Option<String>,
    pub identity: Option<String>,
    pub project_role: Option<String>,
    pub start: usize,
    pub end: usize,
}

fn name(value: &str) -> Option<&str> {
    let value = value.trim();
    let count = value.chars().count();
    ((2..=40).contains(&count)
        && value
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '·' | '-' | '.'))
        && value.chars().any(char::is_alphabetic)
        && ![
            "未知",
            "匿名",
            "不详",
            "待确认",
            "发言人",
            "说话人",
            "参会人员",
            "负责人",
            "本人",
        ]
        .iter()
        .any(|label| value.starts_with(label)))
    .then_some(value)
}

fn split_name_and_note(raw: &str) -> Option<(&str, Option<&str>)> {
    let trimmed = raw.trim().trim_matches('*').trim();
    let (head, note) = if let Some((h, rest)) = trimmed.split_once('（') {
        (h.trim(), rest.strip_suffix('）').or_else(|| rest.split('）').next()))
    } else if let Some((h, rest)) = trimmed.split_once('(') {
        (h.trim(), rest.strip_suffix(')').or_else(|| rest.split(')').next()))
    } else {
        (trimmed, None)
    };
    let clean_name = name(head)?;
    let clean_note = note
        .map(str::trim)
        .filter(|n| {
            !n.is_empty()
                && n.chars().count() <= 32
                && !n.contains("电话")
                && !n.contains("手机")
                && !n.chars().any(|c| c.is_ascii_digit())
        });
    Some((clean_name, clean_note))
}

fn field(value: &str) -> Option<(&str, &str)> {
    let cleaned = value
        .trim()
        .trim_start_matches("- ")
        .trim_start_matches("* ")
        .trim();
    let (label, value) = cleaned.split_once(['：', ':'])?;
    let label = label.trim().trim_matches('*').trim();
    let value = value.trim().trim_matches('*').trim();
    (!value.is_empty() && value.chars().count() <= 160 && !value.chars().any(char::is_control))
        .then_some((label, value))
}

fn apply_field(candidate: &mut PersonMention, label: &str, value: &str) -> bool {
    let target = match label {
        "称呼" | "别名" => &mut candidate.address,
        "身份" | "职务" | "职位" => &mut candidate.identity,
        "项目角色" | "职责" => &mut candidate.project_role,
        _ => return false,
    };
    *target = Some(value.into());
    true
}

fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff)
}

fn plausible_inline_han_name(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    if !(2..=4).contains(&chars.len()) || !chars.iter().all(|c| is_han(*c)) {
        return false;
    }
    const BAD_PREFIX: &[&str] = &[
        "我们", "你们", "他们", "她们", "公司", "团队", "部门", "系统", "平台", "甲方", "乙方",
        "客户", "用户", "项目", "产品", "技术", "研发", "财务", "法务", "运维", "测试", "算法",
        "安全", "外部", "内部", "专人", "相关", "对应", "官方", "代理", "模型", "以下", "上述",
        "各自", "大家", "双方", "多方", "后端", "前端", "数据", "未知", "匿名", "待定", "本人",
    ];
    const BAD_SUFFIX: &[char] = &[
        '部', '组', '队', '司', '厂', '院', '局', '所', '方', '室', '处', '科', '委', '会',
        '群', '端', '库', '云', '网', '厂', '站', '点', '心', '台', '统', '务', '块', '擎',
        '的', '了', '在', '是', '和', '与', '或', '不', '未', '已', '可', '将', '于', '为',
        '人', '员', '者', '们', '来', '去', '做', '办', '写',
    ];
    if BAD_PREFIX.iter().any(|p| raw.starts_with(p)) {
        return false;
    }
    if BAD_SUFFIX.contains(&chars[chars.len() - 1]) {
        return false;
    }
    !chars.iter().any(|c| matches!(c, '的' | '了' | '在' | '是' | '和' | '与' | '或' | '不' | '未' | '已'))
}

fn push_unique(out: &mut Vec<PersonMention>, candidate: PersonMention) {
    if out.len() >= MAX_CANDIDATES {
        return;
    }
    let dup = out.iter().any(|p| {
        p.start == candidate.start && p.name == candidate.name && p.identity == candidate.identity
    });
    if !dup {
        out.push(candidate);
    }
}

fn extract_inline_mentions(line: &str, start: usize, end: usize, out: &mut Vec<PersonMention>) {
    let trimmed = line.trim().trim_start_matches("- ").trim_start_matches("* ").trim();
    if let Some((head, _)) = trimmed.split_once(['：', ':']) {
        let head = head.trim().trim_matches('*').trim();
        let (base, note) = if let Some((h, r)) = head.split_once('（') {
            (h.trim(), r.split('）').next())
        } else if let Some((h, r)) = head.split_once('(') {
            (h.trim(), r.split(')').next())
        } else {
            (head, None)
        };
        const TITLES: &[&str] = &[
            "主任", "经理", "总监", "部长", "处长", "局长", "院长", "校长", "老师", "博士",
            "律师", "医生", "工程师", "总", "工",
        ];
        if let Some(n) = note.map(str::trim).filter(|n| !n.is_empty() && n.chars().count() <= 48 && !n.contains("电话") && !n.contains("手机"))
            && TITLES.iter().any(|t| base.ends_with(t) && (1..=2).contains(&base.trim_end_matches(t).chars().count()))
            && base.chars().all(is_han)
        {
            push_unique(out, PersonMention { name: base.into(), address: None, identity: Some(n.into()), project_role: None, start, end });
        }
    }
    let chars: Vec<char> = line.chars().collect();
    let len = chars.len();
    for i in 0..len {
        if chars[i] == '由' {
            for nlen in [3usize, 2, 4] {
                if i + 1 + nlen + 2 <= len {
                    let cand: String = chars[i + 1..i + 1 + nlen].iter().collect();
                    let verb: String = chars[i + 1 + nlen..i + 1 + nlen + 2].iter().collect();
                    if matches!(verb.as_str(), "负责" | "代为" | "主导" | "牵头" | "审批" | "评审")
                        && plausible_inline_han_name(&cand)
                    {
                        push_unique(out, PersonMention { name: cand, address: None, identity: None, project_role: Some(verb), start, end });
                        break;
                    }
                }
            }
        }
        for role in ["对接人", "审批人", "评审人", "经办人"] {
            let rlen = role.chars().count();
            if i + rlen <= len && chars[i..i + rlen].iter().copied().eq(role.chars()) {
                let mut pos = i + rlen;
                if pos < len && matches!(chars[pos], '为' | '是') {
                    pos += 1;
                }
                for nlen in [3usize, 2, 4] {
                    if pos + nlen <= len {
                        let cand: String = chars[pos..pos + nlen].iter().collect();
                        let next_ok = pos + nlen == len || matches!(chars[pos + nlen], '，' | '。' | '、' | '；' | '：' | '（' | '(' | ',' | '.' | ';' | ' ' | '已' | '负' | '代' | '于' | '跟' | '处' | '确' | '休' | '离' | '接');
                        if next_ok && plausible_inline_han_name(&cand) {
                            push_unique(out, PersonMention { name: cand, address: None, identity: None, project_role: Some(role.into()), start, end });
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// Finds explicit roster/name fields and self-introductions in one source text unit.
/// Positions are Unicode scalar offsets in the original unit.
pub fn extract_mentions(text: &str) -> Vec<PersonMention> {
    let mut results: Vec<PersonMention> = Vec::new();
    let mut offset = 0;
    let mut previous_single = false;
    for line in text.split_inclusive('\n').take(256) {
        let start = offset;
        offset += line.chars().count();
        let line = line.trim_end_matches(['\r', '\n']);
        let end = start + line.chars().count();
        if end - start > MAX_EXCERPT_CHARS {
            previous_single = false;
            continue;
        }
        if results.len() >= MAX_CANDIDATES {
            break;
        }
        let segments: Vec<&str> = line.split(['；', ';', '｜', '|', '丨']).collect();
        let is_person_label = |label: &str| {
            matches!(
                label,
                "姓名"
                    | "人员"
                    | "参会人"
                    | "参会人员"
                    | "参与人"
                    | "参与者"
                    | "与会人员"
                    | "主持人"
                    | "交办人"
                    | "承接人"
                    | "执行人"
                    | "发言人"
                    | "联系人"
                    | "负责人"
                    | "项目负责人"
                    | "技术负责人"
                    | "架构师"
                    | "产品经理"
                    | "算法负责人"
                    | "测试负责人"
                    | "审计负责人"
                    | "开发负责人"
                    | "运维负责人"
                    | "安全负责人"
                    | "对接人"
                    | "审批人"
                    | "评审人"
            )
        };
        let first = segments.first().copied().unwrap_or_default();
        let mut person_idx = segments
            .iter()
            .position(|seg| field(seg).is_some_and(|(l, _)| is_person_label(l)));
        let Some((label, value)) = person_idx
            .and_then(|i| field(segments[i]))
            .or_else(|| {
                let intro = line.trim().strip_prefix("我叫")?;
                person_idx = Some(0);
                Some(("姓名", intro.split(['，', '。', '！', ',']).next()?))
            })
            .or_else(|| field(first))
        else {
            extract_inline_mentions(line, start, end, &mut results);
            previous_single = false;
            continue;
        };
        if !is_person_label(label) {
            let mut applied = false;
            if let Some(candidate) = results
                .last_mut()
                .filter(|candidate| previous_single && end - candidate.start <= MAX_EXCERPT_CHARS)
            {
                applied = apply_field(candidate, label, value);
                if applied {
                    candidate.end = end;
                }
            }
            if !applied {
                extract_inline_mentions(line, start, end, &mut results);
            }
            previous_single = applied;
            continue;
        }
        let trailing = &segments[person_idx.unwrap_or(0).saturating_add(1).min(segments.len())..];
        let before = results.len();
        for (person, note) in value.split(['、', '，', ',']).filter_map(split_name_and_note) {
            if results.len() >= MAX_CANDIDATES {
                break;
            }
            let mut candidate = PersonMention {
                name: person.into(),
                address: None,
                identity: note.map(str::to_owned).or_else(|| {
                    matches!(
                        label,
                        "架构师" | "产品经理" | "项目负责人" | "技术负责人" | "算法负责人" | "测试负责人"
                    )
                    .then(|| label.into())
                }),
                project_role: match label {
                    "主持人" | "交办人" | "承接人" | "执行人" | "负责人" => Some(label.into()),
                    _ => None,
                },
                start,
                end,
            };
            for (label, value) in trailing.iter().copied().filter_map(field) {
                apply_field(&mut candidate, label, value);
            }
            results.push(candidate);
        }
        previous_single = results.len() == before + 1;
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_cjk_bar_and_midline_person_labels_are_extracted() {
        let a = extract_mentions("负责人：林知微丨预算：120万元丨同比：+28%");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].name, "林知微");
        assert_eq!(a[0].project_role.as_deref(), Some("负责人"));
        let b = extract_mentions("灯塔计划Q4营收报告丨负责人：林知微|预算：120万元");
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].name, "林知微");
    }

    #[test]
    fn document_fields_preserve_the_original_evidence_and_separate_same_names() {
        let input = "会议名单\r\n姓名：张琳；称呼：张工\r\n身份：工程师\r\n项目角色：发布负责人\r\n姓名：张琳；身份：运营";
        let people = extract_mentions(input);
        assert_eq!(people.len(), 2);
        assert_eq!(people[0].address.as_deref(), Some("张工"));
        assert_eq!(people[0].identity.as_deref(), Some("工程师"));
        assert_eq!(people[0].project_role.as_deref(), Some("发布负责人"));
        assert_eq!(people[1].identity.as_deref(), Some("运营"));
        let proof: String = input
            .chars()
            .skip(people[0].start)
            .take(people[0].end - people[0].start)
            .collect();
        assert!(proof.starts_with("姓名：张琳"));
        assert!(proof.ends_with("项目角色：发布负责人"));
        assert!(people[0].end < people[1].start);
    }

    #[test]
    fn names_from_transcript_are_candidates_and_anonymous_labels_are_ignored() {
        let people = extract_mentions(
            "发言人：未知\n发言人：说话人 A\n我叫陈可，参加今天的评审。\n参会人员：陈可、林可",
        );
        assert_eq!(
            people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["陈可", "陈可", "林可"]
        );
        assert!(people.iter().all(|p| p.identity.is_none()));
        assert!(extract_mentions("下午交给陈可核对").is_empty());
    }

    #[test]
    fn inline_markdown_roles_and_disambiguated_titles_are_extracted() {
        let doc = "\
- 负责人：林知微\n\
- 核心子模块：星云检索引擎，由陈远航负责开发\n\
- 青松云对接人为周明哲。\n\
- 王主任（财务部，工号 FIN-102）：负责灯塔计划的资金拨付审批。\n\
- 王主任（研发部，工号 RD-208）：负责青禾项目的技术架构评审。\n\
- 负责人：赵思齐\n\
- 安全审计：极光数据库的安全审计由苏婉清负责，2026-11-12 未通过。\n\
- 青松云对接人周明哲已于 2026-11-19 休假，暂由许嘉宁代为处理合同 QS-904 续签事宜。\n\
- 本次任务由技术团队负责推进。\n";
        let people = extract_mentions(doc);
        let names: Vec<&str> = people.iter().map(|p| p.name.as_str()).collect();
        for expected in ["林知微", "陈远航", "周明哲", "王主任", "赵思齐", "苏婉清", "许嘉宁"] {
            assert!(names.contains(&expected), "missing {expected} in {names:?}");
        }
        let wangs: Vec<_> = people.iter().filter(|p| p.name == "王主任").collect();
        assert_eq!(wangs.len(), 2);
        assert_eq!(wangs[0].identity.as_deref(), Some("财务部，工号 FIN-102"));
        assert_eq!(wangs[1].identity.as_deref(), Some("研发部，工号 RD-208"));
        assert!(!names.iter().any(|n| n.contains("团队") || n.contains("技术") || n.contains("星云")));
    }
}
