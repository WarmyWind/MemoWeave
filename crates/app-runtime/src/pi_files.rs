//! User-approved new document copies. Uses EXE's pinned NTFS/no-overwrite writer.
use crate::profile::LocalProfile;
use memoweave_agent_host::ToolError;
use memoweave_desktop::{BuiltinArtifact, UiError, error};
use memoweave_domain::{Epochs, RunId};
use memoweave_execution::{
    OutputFormat,
    native_files::{FileIdentity, OutputRoot},
    verification::ArtifactError,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
struct Saved {
    view: BuiltinArtifact,
    identity: FileIdentity,
    epochs: Epochs,
}
pub(crate) struct Draft<'a> {
    pub format: OutputFormat,
    pub name: &'a str,
    pub text: &'a str,
}
type InputProvider=Arc<dyn Fn()->Result<memoweave_execution::copy_proof::CopyInputSeal,ToolError>+Send+Sync>;
type PublicationProvider=Arc<dyn Fn(&memoweave_execution::copy_proof::VerifiedCopy,Option<&memoweave_execution::copy_proof::CopyInputSeal>,RunId,memoweave_execution::OutputFormat,&dyn Fn()->bool)->memoweave_desktop::BuiltinCopyPublication+Send+Sync>;
pub struct PiFiles {
    identities:Mutex<Option<InputProvider>>,
    publication:Mutex<Option<PublicationProvider>>,
    inputs:Mutex<Option<InputProvider>>,
    root: OutputRoot,
    directory: PathBuf,
    session: RunId,
    files: Mutex<BTreeMap<RunId, Saved>>,
    #[cfg(test)]
    test_barriers: Mutex<Option<Arc<crate::pi_test_barriers::ToolBarriers>>>,
}
fn unavailable() -> UiError {
    error(
        "builtin_output_unavailable",
        "本机会话输出目录未能验证，暂不能新建文件。",
    )
}
fn disk_path(path: &Path) -> Result<PathBuf, UiError> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.starts_with(&[92, 92, 63, 92]) && wide.get(5) == Some(&58) {
        Ok(PathBuf::from(std::ffi::OsString::from_wide(&wide[4..])))
    } else {
        Ok(path.to_path_buf())
    }
}
impl PiFiles {
    pub fn new(profile: &LocalProfile, session: RunId) -> Result<Arc<Self>, UiError> {
        use std::os::windows::fs::MetadataExt;
        let profile_path = disk_path(profile.directory())?;
        let profile_root = OutputRoot::register(&profile_path).map_err(|_| unavailable())?;
        let held = profile_root.pin().map_err(|_| unavailable())?;
        let directory = profile_path.join("exports");
        match std::fs::create_dir(&directory) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(unavailable()),
        }
        let metadata = std::fs::symlink_metadata(&directory).map_err(|_| unavailable())?;
        if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
            return Err(unavailable());
        }
        drop(held);
        let root = OutputRoot::register(&directory).map_err(|_| unavailable())?;
        // Recheck the actual profile after releasing its short creation pin.
        profile_root.pin().map_err(|_| unavailable())?;
        Ok(Arc::new(Self {
            identities:Mutex::new(None),
            publication:Mutex::new(None),
            inputs:Mutex::new(None),
            root,
            directory,
            session,
            files: Mutex::new(BTreeMap::new()),
            #[cfg(test)]
            test_barriers: Mutex::new(None),
        }))
    }
    pub fn leaf(&self, name: &str) -> String {
        format!("weave-{}-{name}", self.session)
    }
    pub(crate) fn directory_is_current(&self) -> bool {
        self.root.pin().is_ok()
    }
    pub fn input_provider(&self,provider:InputProvider)->Result<(),UiError>{
        let mut slot=self.inputs.lock().map_err(|_|unavailable())?;
        if slot.is_some(){return Err(unavailable())}*slot=Some(provider);Ok(())
    }
    pub fn current_input_binding(&self)->Result<memoweave_execution::copy_proof::CopyInputSeal,ToolError>{
        let provider=self.inputs.lock().map_err(|_|ToolError::Unavailable)?.clone().ok_or(ToolError::Unavailable)?;provider()
    }
    pub(crate) fn identity_provider(&self,provider:InputProvider)->Result<(),UiError>{let mut slot=self.identities.lock().map_err(|_|unavailable())?;if slot.is_some(){return Err(unavailable())}*slot=Some(provider);Ok(())}
    pub(crate) fn current_input_identity(&self)->Result<memoweave_execution::copy_proof::CopyInputSeal,ToolError>{let provider=self.identities.lock().map_err(|_|ToolError::Unavailable)?.clone().ok_or(ToolError::Unavailable)?;provider()}
    pub fn publication_provider(&self,provider:PublicationProvider)->Result<(),UiError>{let mut slot=self.publication.lock().map_err(|_|unavailable())?;if slot.is_some(){return Err(unavailable())}*slot=Some(provider);Ok(())}
    #[cfg(test)]
    pub(crate) fn set_test_barriers(&self, barriers: Arc<crate::pi_test_barriers::ToolBarriers>) {
        *self.test_barriers.lock().unwrap() = Some(barriers);
    }
    #[cfg(test)]
    fn create(
        &self,
        name: &str,
        text: &str,
        epochs: Epochs,
        live: &dyn Fn() -> bool,
    ) -> Result<serde_json::Value, ToolError> {
        self.create_tracked(Draft { format: OutputFormat::Markdown, name, text }, epochs, live, &|_| {})
    }
    #[cfg(test)]
    fn create_docx(
        &self,
        name: &str,
        text: &str,
        epochs: Epochs,
        live: &dyn Fn() -> bool,
    ) -> Result<serde_json::Value, ToolError> {
        self.create_tracked(Draft { format: OutputFormat::Docx, name, text }, epochs, live, &|_| {})
    }
    pub(crate) fn create_tracked(
        &self,
        draft: Draft<'_>,
        epochs: Epochs,
        live: &dyn Fn() -> bool,
        uncertain: &dyn Fn(bool),
    ) -> Result<serde_json::Value, ToolError> {
        let Draft { format, name, text } = draft;
        if format == OutputFormat::Markdown {
            return self.write(name, format, text.as_bytes(), epochs, live, uncertain);
        }
        use memoweave_reporting::{ReportAst, ReportBlock, render_docx};
        if text.is_empty() || text.len() > 60000 || text.contains('\r') || !live() {
            return Err(ToolError::Denied);
        }
        let mut lines = text.split('\n');
        let ast = ReportAst {
            schema_version: 1,
            title: lines.next().unwrap_or_default().to_string(),
            blocks: lines
                .map(|line| ReportBlock::Paragraph {
                    text: line.to_string(),
                    sources: vec![],
                })
                .collect(),
            source_index: vec![],
        };
        let rendered = render_docx(&ast).map_err(|_| ToolError::Invalid)?;
        memoweave_execution::verification::verify_rendered(
            memoweave_execution::OutputFormat::Docx,
            &ast,
            &rendered.bytes,
            &rendered.bytes,
        )
        .map_err(|_| ToolError::Unavailable)?;
        self.write(name, format, &rendered.bytes, epochs, live, uncertain)
    }
    fn write(
        &self,
        name: &str,
        format: OutputFormat,
        bytes: &[u8],
        epochs: Epochs,
        live: &dyn Fn() -> bool,
        uncertain: &dyn Fn(bool),
    ) -> Result<serde_json::Value, ToolError> {
        let extension = if format == OutputFormat::Markdown { ".md" } else { ".docx" };
        if !name.to_ascii_lowercase().ends_with(extension)
            || !memoweave_execution::native_files::valid_leaf(name)
            || name.len() > 128
            || bytes.is_empty()
            || bytes.len() > if extension == ".md" { 60000 } else { 8 << 20 }
            || !live()
        {
            return Err(ToolError::Denied);
        }
        let provider=self.inputs.lock().map_err(|_|ToolError::Unavailable)?.clone();
        let inputs=provider.as_ref().map(|p|p()).transpose()?;
        let records = self.files.lock().map_err(|_| ToolError::Unavailable)?;
        if records.len() >= 32 {
            return Err(ToolError::Unavailable);
        }
        let leaf = self.leaf(name);
        let stage = format!(".weave-stage-{}.md", RunId::new());
        let mut file = self
            .root
            .pin()
            .map_err(|_| ToolError::Denied)?
            .create(&stage)
            .map_err(|_| ToolError::Denied)?;
        file.write(bytes, live).map_err(|_| ToolError::Denied)?;
        let before = file.readback().map_err(|_| ToolError::Unavailable)?;
        if before.as_slice() != bytes {
            return Err(ToolError::Unavailable);
        }
        #[cfg(test)]
        if let Some(barriers) = self.test_barriers.lock().unwrap().clone() {
            barriers.reached("file_staged_before_commit", bytes.len());
        }
        uncertain(true);
        let (identity, saved_bytes) = match file.commit(&leaf, live) {
            Ok(result) => result,
            Err(ArtifactError::Collision | ArtifactError::Stale | ArtifactError::InvalidPath | ArtifactError::RootChanged) => {
                uncertain(false);
                return Err(ToolError::Denied);
            }
            Err(_) => return Err(ToolError::Denied),
        };
        if saved_bytes.as_slice() != bytes {
            return Err(ToolError::Unavailable);
        }
        let proof=memoweave_execution::copy_proof::verify_copy(&self.root,&leaf,&identity,bytes,live)
            .map_err(|_|ToolError::Unavailable)?;
        drop(records);
        if let Some(provider)=provider {
            let current=provider()?;
            if inputs.as_ref().is_none_or(|i|i.sha256()!=current.sha256()){return Err(ToolError::Stale)}
        }
        let id=RunId::new();
        let publication=self.publication.lock().map_err(|_|ToolError::Unavailable)?.clone().map(|p|p(&proof,inputs.as_ref(),id,format,live));
        let view = BuiltinArtifact {
            publication,
            input_binding_sha256:inputs.as_ref().map(|i|i.sha256().to_owned()),
            id,
            name: leaf,
            sha256: proof.sha256().to_owned(),
            bytes: proof.bytes().len() as u64,
        };
        let result = serde_json::json!({"artifact":view,"verification":"independent_native_readback","meaning":"New document copy saved; not proof that a business task is completed."});
        let mut records=self.files.lock().map_err(|_|ToolError::Unavailable)?;
        if records.len()>=32||!live(){return Err(ToolError::Unavailable)}
        records.insert(
            view.id,
            Saved {
                view,
                identity,
                epochs,
            },
        );
        Ok(result)
    }
    pub fn artifacts(&self, epochs: &Epochs) -> Vec<BuiltinArtifact> {
        self.files
            .lock()
            .map(|r| {
                r.values()
                    .filter(|s| s.epochs == *epochs)
                    .map(|s| s.view.clone())
                    .collect()
            })
            .unwrap_or_default()
    }
    fn verified_name(&self, id: RunId, epochs: &Epochs) -> Result<String, UiError> {
        let records = self.files.lock().map_err(|_| unavailable())?;
        let saved = records.get(&id).ok_or_else(unavailable)?;
        if saved.epochs != *epochs {
            return Err(unavailable());
        }
        let (identity, bytes) = self
            .root
            .pin()
            .map_err(|_| unavailable())?
            .read(&saved.view.name)
            .map_err(|_| unavailable())?;
        if identity != saved.identity
            || format!("{:x}", Sha256::digest(&*bytes)) != saved.view.sha256
        {
            return Err(unavailable());
        }
        Ok(saved.view.name.clone())
    }
    pub(crate) fn remains_verified(&self, id: RunId, epochs: &Epochs) -> bool {
        self.verified_name(id, epochs).is_ok()
    }
    pub fn open(&self, id: RunId, epochs: &Epochs) -> Result<(), UiError> {
        let name = self.verified_name(id, epochs)?;
        use std::os::windows::ffi::OsStrExt;
        use windows::{
            Win32::UI::Shell::ShellExecuteW,
            core::{PCWSTR, w},
        };
        let file: Vec<u16> = self
            .directory
            .join(name)
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(file.as_ptr()),
                None,
                None,
                windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            )
        };
        if result.0 as usize <= 32 {
            return Err(unavailable());
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn publication_receives_original_file_input_seal_even_if_next_snapshot_changes(){
        let temp=tempfile::tempdir().unwrap();let profile=LocalProfile::open(temp.path()).unwrap();let files=PiFiles::new(&profile,RunId::new()).unwrap();
        let revision=Arc::new(AtomicUsize::new(0));let current=revision.clone();
        files.input_provider(Arc::new(move||memoweave_execution::copy_proof::seal_inputs(&current.load(Ordering::SeqCst),&||true).map_err(|_|ToolError::Stale))).unwrap();
        let original=files.current_input_binding().unwrap().sha256().to_owned();let expected=original.clone();let weak=Arc::downgrade(&files);
        files.publication_provider(Arc::new(move|proof,binding,_,_,_|{
            assert!(!proof.bytes().is_empty());assert_eq!(binding.unwrap().sha256(),expected);
            revision.store(1,Ordering::SeqCst);
            assert_ne!(weak.upgrade().unwrap().current_input_binding().unwrap().sha256(),expected);
            crate::native_copy_publication::pending("input_changed")
        })).unwrap();
        let result=files.create("publication-race.md","actual independently saved draft",profile.policy().cache_stamp().unwrap().epochs,&||true).unwrap();
        assert_eq!(result["artifact"]["input_binding_sha256"],original);
        assert_eq!(result["artifact"]["publication"]["state"],"pending");
        assert!(result["artifact"]["publication"]["work_event"].is_null());
    }
    #[test]
    fn changed_core_inputs_after_commit_return_no_trusted_artifact_and_preserve_new_copy(){
        let temp=tempfile::tempdir().unwrap();let profile=LocalProfile::open(temp.path()).unwrap();let files=PiFiles::new(&profile,RunId::new()).unwrap();let calls=Arc::new(AtomicUsize::new(0));let seen=calls.clone();
        files.input_provider(Arc::new(move||memoweave_execution::copy_proof::seal_inputs(&serde_json::json!({"explicit_control_input_revision":seen.fetch_add(1,Ordering::SeqCst)}),&||true).map_err(|_|ToolError::Stale))).unwrap();
        let epochs=profile.policy().cache_stamp().unwrap().epochs;
        assert!(matches!(files.create("inputs-changed.md","independent copy; no trusted registration",epochs.clone(),&||true),Err(ToolError::Stale)));
        assert!(files.artifacts(&epochs).is_empty());assert_eq!(std::fs::read_dir(&files.directory).unwrap().count(),1);
        assert_eq!(std::fs::read_to_string(files.directory.join(files.leaf("inputs-changed.md"))).unwrap(),"independent copy; no trusted registration");
    }

    #[test]
    fn stable_core_input_seal_is_returned_only_after_real_file_verification(){
        let temp=tempfile::tempdir().unwrap();let profile=LocalProfile::open(temp.path()).unwrap();let files=PiFiles::new(&profile,RunId::new()).unwrap();let inputs=serde_json::json!({"explicit_control_question":"write a draft","source_revision":1});
        let expected=memoweave_execution::copy_proof::seal_inputs(&inputs,&||true).unwrap().sha256().to_owned();
        files.input_provider(Arc::new(move||memoweave_execution::copy_proof::seal_inputs(&inputs,&||true).map_err(|_|ToolError::Stale))).unwrap();
        let value=files.create("bound.md","saved draft, not delivered",profile.policy().cache_stamp().unwrap().epochs,&||true).unwrap();
        assert_eq!(value["artifact"]["input_binding_sha256"],expected);assert_eq!(value["verification"],"independent_native_readback");
    }
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[test]
    fn docx_is_a_real_limited_package_with_exact_unicode_paragraphs_and_no_overwrite() {
        let temp = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(temp.path()).unwrap();
        let files = PiFiles::new(&profile, RunId::new()).unwrap();
        let epoch = profile.policy().cache_stamp().unwrap().epochs;
        let text = "项目初稿 & 待核对\n第一段：金额 123.45 元\n\n第二段 <文字>\n";
        let result = files
            .create_docx("初稿.docx", text, epoch.clone(), &|| true)
            .unwrap();
        let artifact: BuiltinArtifact = serde_json::from_value(result["artifact"].clone()).unwrap();
        let actual = std::fs::read(files.directory.join(&artifact.name)).unwrap();
        assert!(actual.starts_with(b"PK"));
        let document = memoweave_reporting::readback_docx(&actual).unwrap();
        let paragraphs: Vec<_> = document
            .paragraphs
            .iter()
            .map(|p| p.text.as_str())
            .collect();
        assert_eq!(paragraphs, text.split('\n').collect::<Vec<_>>());
        assert!(document.tables.is_empty());
        assert_eq!(artifact.sha256, format!("{:x}", Sha256::digest(actual)));
        assert!(
            files
                .create_docx("初稿.docx", "must not overwrite", epoch.clone(), &|| true)
                .is_err()
        );
        for (name, body) in [
            ("../outside.docx", text),
            ("wrong.md", text),
            ("blank.docx", "\nbody"),
            ("control.docx", "title\n\0bad"),
        ] {
            assert!(
                files
                    .create_docx(name, body, epoch.clone(), &|| true)
                    .is_err()
            );
        }
        assert_eq!(std::fs::read_dir(&files.directory).unwrap().count(), 1);
        assert!(profile.policy().snapshot().unwrap().grants.is_empty());
    }
    #[test]
    fn actual_ntfs_new_copy_is_verified_without_memory_and_cannot_overwrite_or_escape() {
        let temp = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(temp.path()).unwrap();
        let epoch = profile.policy().cache_stamp().unwrap().epochs;
        let seq = profile.storage().memory_seq().unwrap();
        let files = PiFiles::new(&profile, RunId::new()).unwrap();
        assert!(
            files
                .create(
                    "../outside.md",
                    "explicit scope test",
                    epoch.clone(),
                    &|| true
                )
                .is_err()
        );
        assert!(
            files
                .create("wrong.txt", "explicit scope test", epoch.clone(), &|| true)
                .is_err()
        );
        assert!(
            files
                .create("denied.md", "explicit scope test", epoch.clone(), &|| false)
                .is_err()
        );
        let value = files
            .create(
                "approved.md",
                "# 明确编写的测试草稿\n",
                epoch.clone(),
                &|| true,
            )
            .unwrap();
        let artifact: BuiltinArtifact = serde_json::from_value(value["artifact"].clone()).unwrap();
        assert_eq!(
            std::fs::read_to_string(files.directory.join(&artifact.name)).unwrap(),
            "# 明确编写的测试草稿\n"
        );
        assert!(
            files
                .create(
                    "approved.md",
                    "must never overwrite",
                    epoch.clone(),
                    &|| true
                )
                .is_err()
        );
        assert_eq!(std::fs::read_dir(&files.directory).unwrap().count(), 1);
        assert!(
            files
                .open(
                    artifact.id,
                    &Epochs {
                        policy: epoch.policy + 1,
                        deletion: epoch.deletion
                    }
                )
                .is_err()
        );
        assert_eq!(profile.storage().memory_seq().unwrap(), seq);
        assert!(profile.policy().snapshot().unwrap().grants.is_empty());
    }
    #[test]
    fn revocation_after_admission_cleans_staging_and_linked_export_directories_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(temp.path()).unwrap();
        let files = PiFiles::new(&profile, RunId::new()).unwrap();
        let count = AtomicUsize::new(0);
        assert!(
            files
                .create(
                    "cancelled.md",
                    "explicit never-committed body",
                    profile.policy().cache_stamp().unwrap().epochs,
                    &|| count.fetch_add(1, Ordering::SeqCst) == 0
                )
                .is_err()
        );
        assert_eq!(std::fs::read_dir(&files.directory).unwrap().count(), 0);
        drop(files);
        drop(profile);
        let second = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(second.path()).unwrap();
        std::os::windows::fs::symlink_dir(outside.path(), second.path().join("exports")).unwrap();
        assert!(PiFiles::new(&profile, RunId::new()).is_err());
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
