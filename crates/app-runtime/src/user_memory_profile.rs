//! Track 23B: Cross-session editable User Memory Profile (`KBG/8: kbg_user_profile`).
use crate::{
    desktop_root::DesktopRoot,
    kb_store::{KbStore, now_ms},
};
use memoweave_desktop::{UiError, UserMemoryProfile, error};
use memoweave_storage::rusqlite;
use std::collections::BTreeSet;

pub(crate) const MAX_USER_PROFILE_PROMPT_CHARS: usize = 1_200;

fn clean_single_line(raw: &str, max_chars: usize) -> String {
    raw.replace(['\r', '\n', '\t'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect()
}

fn clean_multiline(raw: &str, max_chars: usize) -> String {
    raw.replace("\r\n", "\n")
        .chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

fn clean_list(items: &[String], max_items: usize, max_item_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in items {
        let item = clean_single_line(raw, max_item_chars);
        if !item.is_empty() && seen.insert(item.to_lowercase()) {
            out.push(item);
            if out.len() >= max_items {
                break;
            }
        }
    }
    out
}

pub(crate) fn normalize_user_profile(input: UserMemoryProfile) -> UserMemoryProfile {
    UserMemoryProfile {
        enabled: input.enabled,
        display_role: clean_single_line(&input.display_role, 128),
        reporting_style: clean_multiline(&input.reporting_style, 512),
        focus_projects: clean_list(&input.focus_projects, 24, 128),
        domain_glossary: clean_list(&input.domain_glossary, 64, 160),
        custom_preferences: clean_multiline(&input.custom_preferences, 2_000),
        updated_at_ms: input.updated_at_ms,
    }
}

/// Formats a concise cross-session profile block (`<= 1,200` chars) for chat prompt injection.
/// Returns `None` when disabled or when all fields are empty.
pub(crate) fn format_user_profile_prompt_block(profile: &UserMemoryProfile) -> Option<String> {
    if !profile.enabled {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    if !profile.display_role.trim().is_empty() {
        lines.push(format!("角色身份：{}", profile.display_role.trim()));
    }
    if !profile.reporting_style.trim().is_empty() {
        lines.push(format!("表达与汇报风格：{}", profile.reporting_style.trim()));
    }
    if !profile.focus_projects.is_empty() {
        lines.push(format!("长期关注项目：{}", profile.focus_projects.join("、")));
    }
    if !profile.domain_glossary.is_empty() {
        lines.push(format!("专属术语/约定：{}", profile.domain_glossary.join("；")));
    }
    if !profile.custom_preferences.trim().is_empty() {
        lines.push(format!("个性化偏好：{}", profile.custom_preferences.trim()));
    }
    if lines.is_empty() {
        return None;
    }
    let joined = lines.join("\n");
    if joined.chars().count() <= MAX_USER_PROFILE_PROMPT_CHARS {
        Some(joined)
    } else {
        let mut clipped: String = joined
            .chars()
            .take(MAX_USER_PROFILE_PROMPT_CHARS.saturating_sub(1))
            .collect();
        clipped.push('…');
        Some(clipped)
    }
}

fn profile_err() -> UiError {
    error("user_profile_unavailable", "个人记忆画像读写失败，请稍后重试。")
}

impl KbStore {
    pub(crate) fn get_user_memory_profile(&self) -> Result<UserMemoryProfile, UiError> {
        let row = self
            .storage_reader()
            .query(|db| {
                Ok(db
                    .query_row(
                        "SELECT enabled,display_role,reporting_style,focus_projects_json,domain_glossary_json,custom_preferences,updated_at_ms
                         FROM kbg_user_profile WHERE id=1",
                        [],
                        |r| {
                            Ok(UserMemoryProfile {
                                enabled: r.get::<_, i32>(0)? != 0,
                                display_role: r.get(1)?,
                                reporting_style: r.get(2)?,
                                focus_projects: serde_json::from_str(&r.get::<_, String>(3)?)
                                    .unwrap_or_default(),
                                domain_glossary: serde_json::from_str(&r.get::<_, String>(4)?)
                                    .unwrap_or_default(),
                                custom_preferences: r.get(5)?,
                                updated_at_ms: r.get(6)?,
                            })
                        },
                    )
                    .ok())
            })
            .map_err(|_| profile_err())?;
        Ok(row.unwrap_or_default())
    }

    pub(crate) fn save_user_memory_profile(
        &self,
        input: UserMemoryProfile,
    ) -> Result<UserMemoryProfile, UiError> {
        let mut p = normalize_user_profile(input);
        p.updated_at_ms = now_ms();
        let fp_json = serde_json::to_string(&p.focus_projects).unwrap_or_else(|_| "[]".into());
        let dg_json = serde_json::to_string(&p.domain_glossary).unwrap_or_else(|_| "[]".into());
        self.commit_kbg("save_user_profile", &p, |tx| {
            tx.execute(
                "INSERT INTO kbg_user_profile(id,enabled,display_role,reporting_style,focus_projects_json,domain_glossary_json,custom_preferences,updated_at_ms)
                 VALUES(1,?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled,display_role=excluded.display_role,reporting_style=excluded.reporting_style,focus_projects_json=excluded.focus_projects_json,domain_glossary_json=excluded.domain_glossary_json,custom_preferences=excluded.custom_preferences,updated_at_ms=excluded.updated_at_ms",
                rusqlite::params![
                    i32::from(p.enabled),
                    p.display_role,
                    p.reporting_style,
                    fp_json,
                    dg_json,
                    p.custom_preferences,
                    p.updated_at_ms,
                ],
            )?;
            Ok(serde_json::json!({"updated_at_ms": p.updated_at_ms}))
        })?;
        Ok(p)
    }

    pub(crate) fn active_user_profile_prompt_block(&self) -> Option<String> {
        self.get_user_memory_profile()
            .ok()
            .and_then(|p| format_user_profile_prompt_block(&p))
    }
}

impl DesktopRoot {
    pub(crate) fn get_user_memory_profile_impl(&self) -> Result<UserMemoryProfile, UiError> {
        self.kb_store_ref().get_user_memory_profile()
    }

    pub(crate) fn save_user_memory_profile_impl(
        &self,
        input: UserMemoryProfile,
    ) -> Result<UserMemoryProfile, UiError> {
        self.kb_store_ref().save_user_memory_profile(input)
    }
}
