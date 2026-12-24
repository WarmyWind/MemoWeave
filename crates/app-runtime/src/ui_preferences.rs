//! Atomic Rust-persisted UI preferences (`<profile_root>/ui-preferences.json`),
//! including global font size (`font_size_px: 12..=22`, default `14`).
use crate::desktop_root::DesktopRoot;
use memoweave_desktop::{DesktopView, UiError, UiPreferences, error};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub const UI_PREFERENCES_FILE: &str = "ui-preferences.json";

pub(crate) struct UiPreferencesStore {
    path: PathBuf,
    state: Mutex<UiPreferences>,
}

impl UiPreferencesStore {
    pub fn open(profile_dir: &Path) -> Self {
        let path = profile_dir.join(UI_PREFERENCES_FILE);
        let initial = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<UiPreferences>(&raw).ok())
            .and_then(|prefs| prefs.normalized().ok())
            .unwrap_or_default();
        Self {
            path,
            state: Mutex::new(initial),
        }
    }

    pub fn get(&self) -> UiPreferences {
        self.state.lock().map(|g| g.clone()).unwrap_or_default()
    }

    /// Atomically persists validated & normalized UI preferences.
    /// Returns `(previous, current)`.
    pub fn save(&self, next: UiPreferences) -> Result<(UiPreferences, UiPreferences), UiError> {
        let normalized = next.normalized()?;
        let mut guard = self
            .state
            .lock()
            .map_err(|_| error("ui_preferences_io_error", "界面偏好存储状态不可用。"))?;
        let previous = guard.clone();
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let bytes = serde_json::to_vec_pretty(&normalized)
            .map_err(|_| error("ui_preferences_io_error", "无法序列化界面外观偏好。"))?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, bytes)
            .and_then(|_| fs::rename(&tmp, &self.path))
            .map_err(|_| error("ui_preferences_io_error", "无法写入界面外观偏好文件。"))?;
        *guard = normalized.clone();
        Ok((previous, normalized))
    }

    #[cfg(test)]
    pub fn file_path(&self) -> &Path {
        &self.path
    }
}

impl DesktopRoot {
    pub(crate) fn get_ui_preferences_impl(&self) -> DesktopView {
        DesktopView::UiPreferences {
            preferences: self.ui_preferences_store().get(),
        }
    }

    pub(crate) fn save_ui_preferences_impl(
        &self,
        preferences: UiPreferences,
    ) -> Result<(UiPreferences, UiPreferences), UiError> {
        let (previous, current) = self.ui_preferences_store().save(preferences)?;
        self.notify_topics_changed(&["appearance"]);
        Ok((previous, current))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_desktop::{UI_FONT_SIZE_DEFAULT_PX, UI_FONT_SIZE_MAX_PX, UI_FONT_SIZE_MIN_PX};

    #[test]
    fn ui_preferences_atomic_roundtrip_defaults_and_clamping() {
        let dir = tempfile::tempdir().unwrap();
        let store = UiPreferencesStore::open(dir.path());
        let def = store.get();
        assert_eq!(def.mode, "light");
        assert_eq!(def.shape, "stacked");
        assert_eq!(def.primary, "#1D6FD8");
        assert_eq!(def.secondary, "#0F7B6C");
        assert_eq!(def.font_size_px, UI_FONT_SIZE_DEFAULT_PX);

        let (prev, curr) = store
            .save(UiPreferences {
                mode: "dark".into(),
                shape: "round".into(),
                primary: "#0f7b6c".into(),
                secondary: "#2383e2".into(),
                font_size_px: 18,
            })
            .unwrap();
        assert_eq!(prev, def);
        assert_eq!(curr.font_size_px, 18);
        assert_eq!(curr.primary, "#0F7B6C");
        assert!(store.file_path().is_file());

        // Reopen from disk confirms persistence
        let reopened = UiPreferencesStore::open(dir.path());
        assert_eq!(reopened.get(), curr);

        // Bounds clamping: too small -> 12, too large -> 22
        let (_, low) = reopened
            .save(UiPreferences {
                font_size_px: 8,
                ..curr.clone()
            })
            .unwrap();
        assert_eq!(low.font_size_px, UI_FONT_SIZE_MIN_PX);

        let (_, high) = reopened
            .save(UiPreferences {
                font_size_px: 40,
                ..curr
            })
            .unwrap();
        assert_eq!(high.font_size_px, UI_FONT_SIZE_MAX_PX);
    }
}
