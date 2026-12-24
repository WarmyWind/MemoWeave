//! Native OS file-drop inbox. Opaque IDs cross IPC; paths and bytes never do.
use crate::{desktop_imports::DesktopImports, native_import::SelectedImport};
use memoweave_desktop::*;
use memoweave_domain::RunId;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[derive(Default)]
struct State {
    revision: u64,
    files: Vec<(Instant, ImportSelection)>,
    error: Option<String>,
}
pub(crate) struct NativeDrops {
    imports: Arc<DesktopImports>,
    state: Mutex<State>,
}
fn stale() -> UiError {
    error(
        "native_drop_expired",
        "拖入的资料已移除或到期，请重新拖入。",
    )
}
impl NativeDrops {
    pub fn new(imports: Arc<DesktopImports>) -> Arc<Self> {
        Arc::new(Self {
            imports,
            state: Mutex::new(State::default()),
        })
    }
    fn prune(&self, state: &mut State) {
        state.files.retain(|(until, file)| {
            if *until > Instant::now() {
                true
            } else {
                let _ = self.imports.staging().discard(file.id);
                false
            }
        });
    }
    pub fn stage(&self, paths: &[PathBuf]) -> Result<(), UiError> {
        let mut state = self.state.lock().map_err(|_| stale())?;
        self.prune(&mut state);
        let result = (|| {
            if paths.is_empty() || paths.len() + state.files.len() > 8 {
                return Err(error(
                    "native_drop_limit",
                    "一次最多待确认八份文件；文件夹请使用设置中的文件夹导入。",
                ));
            }
            // Freeze every input before admitting any member of this delivery.
            let mut frozen = vec![];
            let mut bytes = 0usize;
            for path in paths {
                let file = SelectedImport::open(path)?;
                bytes = bytes.checked_add(file.bytes().len()).ok_or_else(stale)?;
                if bytes > 128 << 20 {
                    return Err(error(
                        "native_drop_limit",
                        "拖入文件总大小最多 128 MiB，请分批添加。",
                    ));
                }
                frozen.push(file)
            }
            let mut staged: Vec<ImportSelection> = vec![];
            for file in frozen {
                match self.imports.staging().stage(file) {
                    Ok(v) => staged.push(v),
                    Err(e) => {
                        for v in staged {
                            let _ = self.imports.staging().discard(v.id);
                        }
                        return Err(e);
                    }
                }
            }
            state.files.extend(staged.into_iter().map(|s| {
                (
                    Instant::now() + Duration::from_secs(s.expires_in_seconds),
                    s,
                )
            }));
            Ok(())
        })();
        state.revision = state.revision.saturating_add(1);
        state.error = result.as_ref().err().map(|e: &UiError| e.message.clone());
        result
    }
    pub fn snapshot(&self) -> Result<NativeDropSnapshot, UiError> {
        let mut state = self.state.lock().map_err(|_| stale())?;
        self.prune(&mut state);
        Ok(NativeDropSnapshot {
            revision: state.revision,
            selections: state.files.iter().map(|(_, s)| s.clone()).collect(),
            error: state.error.clone(),
        })
    }
    pub fn take(&self, id: RunId) -> Result<ImportSelection, UiError> {
        let mut state = self.state.lock().map_err(|_| stale())?;
        self.prune(&mut state);
        let index = state
            .files
            .iter()
            .position(|(_, s)| s.id == id)
            .ok_or_else(stale)?;
        state.revision = state.revision.saturating_add(1);
        Ok(state.files.remove(index).1)
    }
    pub fn discard(&self, id: RunId) -> Result<(), UiError> {
        let v = self.take(id)?;
        self.imports.staging().discard(v.id)
    }
}
