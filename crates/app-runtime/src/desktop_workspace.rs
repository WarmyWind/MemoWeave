//! Native workbench commands are read from the current user input, not from recalled material.
use super::*;
use chrono::{Datelike, NaiveDate};
use memoweave_memory::EntityKind;
use memoweave_reporting::ReportSpec;

#[derive(Debug, PartialEq, Eq)]
enum Intent<'a> {
    Tasks,
    CaptureStatus,
    Pause,
    Resume,
    AudioCaptureSettings,
    Settings(WorkspaceSettingsTarget),
    Report(&'a str),
    Speaker { context: &'a str, name: &'a str },
    Ordinary,
}

fn command_text(text: &str) -> &str {
    let mut text = text
        .trim()
        .trim_end_matches(['。', '.', '！', '!', '？', '?']);
    for prefix in ["织记，", "请", "帮我", "麻烦"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim_start();
        }
    }
    text
}

fn intent(text: &str) -> Intent<'_> {
    use WorkspaceSettingsTarget as Setting;
    let text = command_text(text);
    match text {
        "查一下待办"
        | "查一下我的待办"
        | "查看待办"
        | "有哪些待办"
        | "今天有哪些待办"
        | "今天的待办"
        | "我有什么待办"
        | "我的待办"
        | "我还有哪些待办" => return Intent::Tasks,
        "查看采集状态" | "现在哪些来源在采集" | "现在在录音吗" | "采集状态" =>
        {
            return Intent::CaptureStatus;
        }
        "暂停采集" | "暂停全部采集" | "暂停所有采集" | "暂停电脑和手机采集" => {
            return Intent::Pause;
        }
        "暂停电脑和手机收音" | "暂停电脑和手机的收音" => {
            return Intent::AudioCaptureSettings;
        }
        "恢复采集" | "恢复已暂停采集" | "继续采集" => return Intent::Resume,
        "打开模型设置" | "配置模型" | "配置助理" | "设置模型" => {
            return Intent::Settings(Setting::Model);
        }
        "打开记忆设置" | "开启工作记忆" | "关闭工作记忆" => {
            return Intent::Settings(Setting::Memory);
        }
        "开启麦克风" | "开始收音" | "开启录音" | "开启音频采集" | "关闭麦克风" | "停止录音"
        | "关闭录音" => return Intent::Settings(Setting::Microphone),
        "开启窗口采集" | "关闭窗口采集" | "设置窗口采集" => {
            return Intent::Settings(Setting::Screen);
        }
        "设置手机" | "连接手机" | "开启手机采集" | "关闭手机采集" => {
            return Intent::Settings(Setting::Phone);
        }
        "打开采集设置" | "开启采集" | "停止采集" => {
            return Intent::Settings(Setting::Capture);
        }
        "设置我的称呼" | "打开个人设置" => return Intent::Settings(Setting::Owner),
        _ => {}
    }
    let speaker = text
        .strip_prefix('把')
        .and_then(|rest| rest.split_once("改为").or_else(|| rest.split_once("改成")))
        .or_else(|| {
            let (left, right) = text.split_once('是')?;
            Some((left, right.strip_suffix("说的")?))
        });
    if let Some((context, name)) = speaker {
        let name = name.trim();
        if (context.contains("发言") || context.contains("那段") || context.contains("说话人"))
            && !context.ends_with('不')
            && (2..=40).contains(&name.chars().count())
            && name
                .chars()
                .all(|c| c.is_alphabetic() || matches!(c, ' ' | '·' | '-'))
            && !name.contains("不是")
        {
            return Intent::Speaker { context, name };
        }
    }
    if !text.contains(['\n', '“', '”', '「', '」', '？', '?'])
        && !["不要", "不用", "别做", "不需要", "如何", "怎么", "假设"]
            .iter()
            .any(|word| text.contains(word))
        && ["汇报", "周报", "月报"]
            .iter()
            .any(|word| text.contains(word))
    {
        let action = [
            "生成",
            "制作",
            "写",
            "做",
            "准备",
            "起草",
            "撰写",
            "整理成",
            "出一份",
        ]
        .iter()
        .find_map(|&prefix| text.strip_prefix(prefix));
        if let Some(body) = action {
            return Intent::Report(body);
        }
        if text.starts_with('把') && (text.contains("整理成") || text.contains("写成")) {
            return Intent::Report(&text['把'.len_utf8()..]);
        }
    }
    Intent::Ordinary
}

fn report_dates(text: &str, at: &TimeMark) -> Option<(NaiveDate, NaiveDate)> {
    let today = at
        .utc
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .date_naive();
    let dates: Vec<_> = text
        .split(|c: char| !c.is_ascii_digit() && c != '-')
        .filter(|part| part.len() == 10)
        .take(3)
        .collect();
    if !dates.is_empty() {
        let [first, last] = dates.as_slice() else {
            return None;
        };
        let parse = |value: &str| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok();
        return Some((parse(first)?, parse(last)?));
    }
    let week = today.checked_sub_days(chrono::Days::new(
        today.weekday().num_days_from_monday().into(),
    ))?;
    if text.contains("上周") || text.contains("上星期") || text.contains("上个星期") {
        return Some((
            week.checked_sub_days(chrono::Days::new(7))?,
            week.pred_opt()?,
        ));
    }
    if text.contains("本周") || text.contains("这周") {
        return Some((week, today));
    }
    if text.contains("上月") || text.contains("上个月") {
        let previous = ReportSpec::previous_month(at).ok()?;
        let local = |time: &TimeMark| {
            time.utc
                .with_timezone(&chrono_tz::Asia::Shanghai)
                .date_naive()
        };
        return Some((local(&previous.start), local(&previous.end).pred_opt()?));
    }
    if text.contains("本月") || text.contains("这个月") {
        return Some((today.with_day(1)?, today));
    }
    None
}

fn report_project(text: &str) -> String {
    if text.contains("全部项目") || text.contains("所有项目") {
        return String::new();
    }
    let Some(index) = text.find("项目") else {
        return String::new();
    };
    let mut name = &text[..index];
    for marker in [
        "一份",
        "关于",
        "上个月",
        "这个月",
        "上月",
        "本月",
        "上周",
        "本周",
        "这周",
        "上星期",
        "上个星期",
        "至",
        "到",
    ] {
        if let Some((_, following)) = name.rsplit_once(marker) {
            name = following
                .trim_start_matches(|c: char| c.is_ascii_digit() || c == '-' || c.is_whitespace());
        }
    }
    name = name
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, '：' | ':' | '，' | ',' | '的'));
    if name.is_empty() || name.chars().count() > 40 {
        return String::new();
    }
    format!("{name}项目")
}

fn skill(name: &str) -> Result<(), UiError> {
    let package =
        memoweave_agent_host::skills::SkillPackage::builtin().map_err(|_| unavailable())?;
    if !package.skills.iter().any(|entry| entry.name == name) {
        return Err(unavailable());
    }
    Ok(())
}

impl DesktopRoot {
    pub(super) fn run_workspace_command(
        &self,
        operation: RunId,
        text: &str,
        event: Option<EntityId>,
    ) -> Result<DesktopView, UiError> {
        let route = |route| Ok(DesktopView::WorkspaceRoute { route });
        match intent(text) {
            Intent::Ordinary => route(WorkspaceRoute::Unhandled),
            Intent::Settings(target) => route(WorkspaceRoute::Settings { target }),
            Intent::AudioCaptureSettings => route(WorkspaceRoute::AudioCaptureSettings),
            Intent::Tasks => match self.work_queue(None, None) {
                Err(failure) if failure.code == "owner_profile_required" => {
                    route(WorkspaceRoute::Settings {
                        target: WorkspaceSettingsTarget::Owner,
                    })
                }
                result => result,
            },
            Intent::CaptureStatus => self.capture_control_status(),
            Intent::Pause => {
                skill("workspace-control")?;
                self.pause_all_capture()
            }
            Intent::Resume => {
                let DesktopView::CaptureControl { control } = self.capture_control_status()? else {
                    return Err(unavailable());
                };
                if control.paused {
                    self.resume_paused_capture(control.version)
                } else {
                    route(WorkspaceRoute::Settings {
                        target: WorkspaceSettingsTarget::Capture,
                    })
                }
            }
            Intent::Report(text) => self.route_report(operation, text),
            Intent::Speaker { context, name } => route(WorkspaceRoute::SpeakerReview {
                name: name.into(),
                episodes: self.speaker_targets(event, context)?,
            }),
        }
    }

    fn route_report(&self, operation: RunId, text: &str) -> Result<DesktopView, UiError> {
        skill("work-report")?;
        let policy_revision = self.report_stamp()?.epochs.policy;
        let dates = report_dates(text, &now());
        let project_query = report_project(text);
        let mut projects = vec![];
        if !project_query.is_empty() {
            let exact = self
                .modules
                .memory
                .find_entities(&project_query, None)
                .map_err(|_| unavailable())?;
            let entries = if exact.is_empty() {
                self.modules
                    .memory
                    .find_entities(project_query.trim_end_matches("项目"), None)
                    .map_err(|_| unavailable())?
            } else {
                exact
            };
            projects = entries
                .into_iter()
                .filter(|entry| entry.entity.kind == EntityKind::Project)
                .take(16)
                .map(|entry| DetailPerson {
                    id: entry.entity.id,
                    name: entry.entity.name,
                    status: "current".into(),
                })
                .collect();
        }
        let all = ["全部项目", "所有项目", "全部已授权项目"]
            .iter()
            .any(|name| text.contains(name))
            && !["只看", "仅限", "只包含", "排除", "除外", "除了"]
                .iter()
                .any(|word| text.contains(word));
        if let Some((start, end)) = dates
            && (all || projects.len() == 1)
        {
            return self.create_scoped_work_report(
                operation,
                policy_revision,
                &start.to_string(),
                &end.to_string(),
                projects.first().map(|project| project.id),
            );
        }
        let (start, end) = dates.map_or((None, None), |(start, end)| {
            (Some(start.to_string()), Some(end.to_string()))
        });
        Ok(DesktopView::WorkspaceRoute {
            route: WorkspaceRoute::ReportScope {
                start,
                end,
                project_query,
                projects,
                all_projects: all,
                expected_policy: policy_revision,
                skill: "work-report".into(),
            },
        })
    }

    fn speaker_targets(
        &self,
        event: Option<EntityId>,
        context: &str,
    ) -> Result<Vec<SpeakerReviewTarget>, UiError> {
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(unavailable());
        }
        let date = now()
            .utc
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .date_naive();
        let date = [("前天", 2), ("昨天", 1), ("今天", 0)]
            .into_iter()
            .find_map(|(word, n)| {
                context
                    .contains(word)
                    .then(|| date.checked_sub_days(chrono::Days::new(n)))
                    .flatten()
            });
        let mut ids = vec![];
        if let Some(event) = event {
            let record = self
                .modules
                .outcomes
                .event(event, &UseScope::LongTerm, &stamp.epochs)
                .map_err(|_| unavailable())?;
            ids.push((record.event.episode_id, String::new()));
        } else {
            let DesktopView::WorkObservations { items, .. } = self.list_observations(None)? else {
                return Err(unavailable());
            };
            ids = items
                .into_iter()
                .filter(|item| {
                    date.is_none_or(|date| item.time_label.starts_with(&date.to_string()))
                })
                .take(8)
                .map(|item| (item.id, item.time_label))
                .collect();
        }
        let mut targets = vec![];
        for (id, time) in ids {
            let Ok(detail) = self
                .event_details
                .context_detail(DetailContext::Observation, id)
            else {
                continue;
            };
            for (source, unit) in detail
                .sources
                .iter()
                .flat_map(|source| source.units.iter().map(move |unit| (source, unit)))
            {
                let Some(segment) = &unit.speaker_review_key else {
                    continue;
                };
                targets.push(SpeakerReviewTarget {
                    episode: id,
                    version: detail.version.clone(),
                    segment: segment.clone(),
                    label: format!(
                        "{time} {} · {}",
                        source.label,
                        unit.text.chars().take(80).collect::<String>()
                    )
                    .trim()
                    .into(),
                });
                if targets.len() == 12 {
                    break;
                }
            }
            if targets.len() == 12 {
                break;
            }
        }
        if !self.profile.policy().cache_is_current(&stamp)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(unavailable());
        }
        Ok(targets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_commands_do_not_trigger_from_quotes_negations_or_questions_about_reports() {
        assert_eq!(
            intent("请暂停电脑和手机的收音。"),
            Intent::AudioCaptureSettings
        );
        assert_eq!(intent("请暂停全部采集。"), Intent::Pause);
        assert_eq!(intent("我还有哪些待办？"), Intent::Tasks);
        for text in [
            "不要暂停采集",
            "文档里说“暂停采集”",
            "什么是暂停采集",
            "如果暂停采集会怎样",
            "上周做了什么",
            "如何制作月报",
            "生成一份不要写的周报",
        ] {
            assert_eq!(intent(text), Intent::Ordinary, "{text}");
        }
        assert_eq!(
            intent("帮我做一份上周灯塔项目的周报"),
            Intent::Report("一份上周灯塔项目的周报")
        );
        assert_eq!(report_project("一份上周灯塔项目的周报"), "灯塔项目");
        assert!(matches!(
            intent("把昨天交接会那段发言改为张琳"),
            Intent::Speaker { name: "张琳", .. }
        ));
    }

    #[test]
    fn relative_report_dates_use_local_week_and_abstain_on_incomplete_explicit_ranges() {
        let at = TimeMark {
            utc: "2026-11-21T02:00:00Z".parse().unwrap(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let labels = |query| {
            report_dates(query, &at).map(|(start, end)| (start.to_string(), end.to_string()))
        };
        assert_eq!(
            labels("上周的周报"),
            Some(("2026-11-09".into(), "2026-11-15".into()))
        );
        assert_eq!(
            labels("上个月所有项目"),
            Some(("2026-10-01".into(), "2026-10-31".into()))
        );
        assert_eq!(
            labels("2026-10-03 至 2026-10-08"),
            Some(("2026-10-03".into(), "2026-10-08".into()))
        );
        assert_eq!(labels("2026-10-03"), None);
    }

    #[cfg(windows)]
    #[test]
    fn workspace_runs_against_native_capture_task_and_report_storage() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let run = |text: &str| {
            root.handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::RunWorkspaceCommand {
                    text: text.into(),
                    event: None,
                },
            })
        };
        let current = || root.profile.policy().cache_stamp().unwrap().epochs.policy;
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: current(),
            },
        })
        .unwrap();
        assert!(
            matches!(run("查看采集状态").unwrap(), DesktopView::CaptureControl { control } if !control.paused)
        );
        assert!(matches!(
            run("不要暂停采集").unwrap(),
            DesktopView::WorkspaceRoute {
                route: WorkspaceRoute::Unhandled
            }
        ));
        assert!(
            matches!(run("查看采集状态").unwrap(), DesktopView::CaptureControl { control } if !control.paused)
        );
        assert!(matches!(
            run("暂停电脑和手机收音").unwrap(),
            DesktopView::WorkspaceRoute {
                route: WorkspaceRoute::AudioCaptureSettings
            }
        ));
        assert!(
            matches!(run("暂停全部采集").unwrap(), DesktopView::CaptureControl { control } if control.paused)
        );
        assert!(
            matches!(run("恢复采集").unwrap(), DesktopView::CaptureControl { control } if !control.paused)
        );
        let DesktopView::OwnerProfile { profile } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetOwnerProfile {},
            })
            .unwrap()
        else {
            panic!("missing owner profile")
        };
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetOwnerProfile {
                display_name: "验收用户".into(),
                expected_revision: profile.revision,
                expected_policy: profile.policy_revision,
            },
        })
        .unwrap();
        assert!(
            matches!(run("今天有哪些待办").unwrap(), DesktopView::WorkQueue { tasks, .. } if tasks.is_empty())
        );
        assert!(matches!(
            run("上周有哪些进展").unwrap(),
            DesktopView::WorkspaceRoute {
                route: WorkspaceRoute::Unhandled
            }
        ));
        assert!(matches!(
            run("生成上周的汇报").unwrap(),
            DesktopView::WorkspaceRoute {
                route: WorkspaceRoute::ReportScope {
                    start: Some(_),
                    end: Some(_),
                    ..
                }
            }
        ));
        let DesktopView::WorkReport { report } = run("生成上月全部项目的汇报").unwrap()
        else {
            panic!("missing report");
        };
        let period = report.coverage.as_ref().unwrap().period.clone();
        assert!(period.start.utc < period.end.utc);
        assert!(
            matches!(root.work_report(report.body.entity_id).unwrap(), DesktopView::WorkReport { report: found } if found.body == report.body)
        );
    }
}
