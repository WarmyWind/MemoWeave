//! Core-owned output capabilities and a recoverable, metadata-only save ledger.
use crate::{native_files::*, verification::*, *};
use memoweave_domain::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_reporting::{ReportAst, ReportBodyVersion, ReportOutputFormat, output_ast, render_docx, render_markdown};
use memoweave_storage::{
    CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView, StorageError,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::BTreeMap, path::Path, sync::Mutex};
use zeroize::Zeroize;
use zeroize::Zeroizing;

pub fn artifact_migration() -> Migration {
    Migration {
        owner: "EXE",
        version: 2,
        tables: &["exe_artifacts"],
        sql: include_str!("../migrations/002_artifacts.sql"),
    }
}
/// Constructed by Core from a directory picker/registered resource, never from
/// model output. Holding this value alone does not establish a current grant.
pub struct BoundOutputRoot {
    resource: Resource,
    root: OutputRoot,
}
impl BoundOutputRoot {
    pub fn register(resource: Resource, chosen: &Path) -> Result<Self, ArtifactError> {
        if resource.channel != Channel::OutputDirectory
            || resource.id.is_empty()
            || resource.id.len() > 4096
        {
            return Err(ArtifactError::InvalidPath);
        }
        Ok(Self {
            resource,
            root: OutputRoot::register(chosen)?,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SaveState {
    Pending,
    Staged,
    Verified,
    Unknown,
    Collision,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactReceipt {
    pub artifact: EntityId,
    pub run: RunId,
    pub action: RunId,
    pub input_package: RunId,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub input_binding_sha256:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub native_input_binding_sha256:Option<String>,
    pub scope_revision: RevisionRef,
    pub format: OutputFormat,
    pub leaf_name: String,
    pub root_resource: Resource,
    pub file_identity: FileIdentity,
    pub sha256: String,
    pub bytes: u64,
    pub verified_at: TimeMark,
    /// Stable first-save time survives re-verification. Older ledgers may lack it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<TimeMark>,
}
/// Only this module's successful independent read can construct this proof.
/// Deserializing a model/DB receipt cannot create a VerifiedArtifact.
#[derive(Debug)]
pub struct VerifiedArtifact {
    receipt: ArtifactReceipt,
}
impl VerifiedArtifact {
    pub(crate) fn from_copy_receipt(receipt:ArtifactReceipt)->Self{Self {receipt}}
    pub fn receipt(&self) -> &ArtifactReceipt {
        &self.receipt
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    key: String,
    revision: u64,
    request_sha256: String,
    root_identity: FileIdentity,
    use_scope: UseScope,
    state: SaveState,
    staging_leaf: String,
    receipt: Option<ArtifactReceipt>,
    artifact: EntityId,
}
pub struct ArtifactStore {
    writer: ModuleWriter,
    reader: ReadView,
    clock: ExecutionClock,
    edits: Mutex<()>,
    temporary: Mutex<BTreeMap<String, Record>>,
}

struct SaveFile<'a> {
    run: RunId,
    action: RunId,
    scope_revision: &'a RevisionRef,
    epochs: &'a Epochs,
    use_scope: &'a UseScope,
    input_package: RunId,
    inputs: crate::copy_proof::CopyInputSeal,
    ast: &'a ReportAst,
    format: OutputFormat,
    filename: String,
    input_hash: String,
    rendered: Zeroizing<Vec<u8>>,
    recover_collision: bool,
}
impl ArtifactStore {
    pub(crate) fn lifecycle_ready(&self) -> bool {
        self.reader.query(|db|db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='exe_artifacts'",[],|r|r.get::<_,i64>(0))).is_ok_and(|n|n==1)
    }
    pub(crate) fn erase_lifecycle_runs(
        &self,
        c: &memoweave_domain::ports::LifecycleCommand,
        ids: &[RunId],
        gate: &ExecutionLifecycleGate,
    ) -> Result<(), DomainError> {
        let fail = || run_state::lifecycle::lifecycle_error(c);
        let spec = CommandSpec {
            idempotency_key: format!("exe:lifecycle:artifacts:{}", c.operation_id),
            input_hash: hash(&serde_json::to_vec(&(c, ids)).map_err(|_| fail())?),
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.erase_runs(ids, &spec, Some(c.operation_id), &|| gate(c))
            .map_err(|_| fail())
    }

    pub(crate) fn erase_runs(
        &self,
        ids: &[RunId],
        spec: &CommandSpec,
        operation: Option<RunId>,
        live: &dyn Fn() -> bool,
    ) -> Result<(), ExecutionError> {
        if !live() || !self.lifecycle_ready() {
            return Err(ExecutionError::Stale);
        }
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let runs = ids
            .iter()
            .map(ToString::to_string)
            .collect::<std::collections::BTreeSet<_>>();
        let matches = |key: &str| {
            key.split_once(':')
                .is_some_and(|(run, _)| runs.contains(run))
        };
        let raw = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT action_key,metadata_json FROM exe_artifacts LIMIT 100001",
                    [],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| ExecutionError::Persistence)?;
        if raw.len() > 100000 {
            return Err(ExecutionError::Persistence);
        }
        let mut keys = vec![];
        for (key, raw) in raw {
            let record: Record = serde_json::from_str(&raw).map_err(|_| ExecutionError::Persistence)?;
            if key != record.key {
                return Err(ExecutionError::Persistence);
            }
            if matches(&key) {
                keys.push(key);
            }
        }
        self.writer.command(spec,||if live(){Ok(())}else{Err(StorageError::Rejected("artifact_lifecycle_revoked".into()))},|tx|{
            for key in &keys{tx.execute("DELETE FROM exe_artifacts WHERE action_key=?1",[key])?;}
            tx.emit("execution.artifact.lifecycle",json!({"operation_id":operation,"removed_metadata":keys.len(),"user_files_untouched":true}))?;Ok(json!(true))
        }).map_err(|_| ExecutionError::Persistence)?;
        self.temporary.lock().map_err(|_| ExecutionError::Persistence)?.retain(|key, r| {
            if !matches(key) {
                return true;
            }
            r.staging_leaf.zeroize();
            if let Some(receipt) = &mut r.receipt {
                receipt.leaf_name.zeroize();
                receipt.root_resource.id.zeroize();
            }
            false
        });
        Ok(())
    }
    /// Root can register the actual verified output with ING; caller paths/model bytes never substitute for this read.
    pub fn read_verified(
        &self,
        proof: &VerifiedArtifact,
        root: &BoundOutputRoot,
        live: &dyn Fn() -> bool,
    ) -> Result<Zeroizing<Vec<u8>>, ArtifactError> {
        if !live() || proof.receipt.root_resource != root.resource {
            return Err(ArtifactError::Stale);
        }
        let (id, bytes) = root.root.pin()?.read(&proof.receipt.leaf_name)?;
        if id != proof.receipt.file_identity
            || bytes.len() as u64 != proof.receipt.bytes
            || hash(&bytes) != proof.receipt.sha256
        {
            return Err(ArtifactError::Unknown);
        }
        if !live() {
            return Err(ArtifactError::Stale);
        }
        Ok(bytes)
    }
    pub fn new(writer: ModuleWriter, reader: ReadView, clock: ExecutionClock) -> Self {
        Self {
            writer,
            reader,
            clock,
            edits: Mutex::new(()),
            temporary: Mutex::new(BTreeMap::new()),
        }
    }
    fn load(&self, key: &str, scope: &UseScope) -> Result<Option<Record>, ArtifactError> {
        if matches!(scope, UseScope::RunOnly { .. }) {
            return Ok(self
                .temporary
                .lock()
                .map_err(|_| ArtifactError::Persistence)?
                .get(key)
                .cloned());
        }
        match self.reader.query(|c| {
            c.query_row(
                "SELECT metadata_json FROM exe_artifacts WHERE action_key=?1",
                [key],
                |r| r.get::<_, String>(0),
            )
        }) {
            Ok(raw) => serde_json::from_str(&raw)
                .map(Some)
                .map_err(|_| ArtifactError::Persistence),
            Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => Ok(None),
            _ => Err(ArtifactError::Persistence),
        }
    }
    fn persist(
        &self,
        row: &mut Record,
        epochs: &Epochs,
        live: &dyn Fn() -> bool,
    ) -> Result<(), ArtifactError> {
        if row.revision >= MAX_WIRE_INTEGER || !live() {
            return Err(ArtifactError::Stale);
        }
        let previous = row.revision;
        row.revision += 1;
        if matches!(row.use_scope, UseScope::RunOnly { .. }) {
            let mut rows = self
                .temporary
                .lock()
                .map_err(|_| ArtifactError::Persistence)?;
            if rows.len() >= 1024 && !rows.contains_key(&row.key) {
                row.revision = previous;
                return Err(ArtifactError::Persistence);
            }
            if !live() {
                row.revision = previous;
                return Err(ArtifactError::Stale);
            }
            rows.insert(row.key.clone(), row.clone());
            return Ok(());
        }
        let raw = serde_json::to_string(row).map_err(|_| ArtifactError::Persistence)?;
        let spec = CommandSpec {
            idempotency_key: format!("exe:artifact:{}:{}", row.key, row.revision),
            input_hash: hash(raw.as_bytes()),
            epochs: epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("artifact:{}", row.key),
                expected_revision: previous,
            }],
        };
        let result = self.writer.command(&spec, || if live() { Ok(()) } else { Err(StorageError::Rejected("artifact_gate_changed".into())) }, |tx| {
            tx.execute("INSERT INTO exe_artifacts VALUES(?1,?2,?3) ON CONFLICT(action_key) DO UPDATE SET revision=excluded.revision,metadata_json=excluded.metadata_json",
                rusqlite::params![&row.key, row.revision as i64, raw])?;
            tx.emit("execution.artifact.changed", json!({"artifact":row.artifact,"state":row.state}))?;
            Ok(json!({"artifact":row.artifact,"revision":row.revision}))
        });
        if result.is_err() {
            row.revision = previous;
            return Err(ArtifactError::Persistence);
        }
        Ok(())
    }
    pub fn end_run(&self, run: RunId) -> Result<(), ArtifactError> {
        let _edit = self.edits.lock().map_err(|_| ArtifactError::Persistence)?;
        self.temporary
            .lock()
            .map_err(|_| ArtifactError::Persistence)?
            .retain(|_, r| !matches!(&r.use_scope, UseScope::RunOnly { run_id } if *run_id == run));
        Ok(())
    }
    /// Same run/action/format is an immutable operation. Retries re-open the
    /// recorded file; only a new explicit action may generate a new version.
    pub fn save(
        &self,
        request: &ExecutionRequest,
        draft: &BackendDraft,
        action: RunId,
        format: OutputFormat,
        root: &BoundOutputRoot,
        live: &dyn Fn() -> bool,
    ) -> Result<VerifiedArtifact, ArtifactError> {
        if !live()
            || request.scope.output_root != root.resource
            || !request.scope.formats.contains(&format)
            || draft.input_package != request.context.package_id
            || draft.ast.validate().is_err()
            || matches!(request.scope.use_scope, UseScope::RunOnly {run_id} if run_id != request.run)
        {
            return Err(ArtifactError::Stale);
        }
        let rendered = match format {
            OutputFormat::Markdown => render_markdown(&draft.ast),
            OutputFormat::Docx => render_docx(&draft.ast),
        }
        .map_err(|_| ArtifactError::Verification)?;
        let inputs=crate::copy_proof::seal_inputs(&request.context,live)?;
        let fingerprint = Zeroizing::new(
            serde_json::to_vec(&(request, &draft.ast, action, format, root.root.identity()))
                .map_err(|_| ArtifactError::Verification)?,
        );
        self.save_file(SaveFile {
            run: request.run,
            action,
            scope_revision: &request.scope.revision,
            epochs: &request.scope.epochs,
            use_scope: &request.scope.use_scope,
            input_package: draft.input_package,
            inputs,
            ast: &draft.ast,
            format,
            filename: format!("{}-{}.{}", request.output_stem, action, file_extension(format)),
            input_hash: hash(&fingerprint),
            rendered: Zeroizing::new(rendered.bytes),
            recover_collision: false,
        }, root, live)
    }

    /// Trusted Root call after a native folder selection. Each body/format has
    /// one durable action. Retrying a readback never creates a new final file.
    pub fn save_report_revision(
        &self,
        report: &ReportBodyVersion,
        format: ReportOutputFormat,
        epochs: &Epochs,
        root: &BoundOutputRoot,
        live: &dyn Fn() -> bool,
    ) -> Result<VerifiedArtifact, ArtifactError> {
        if report.use_scope != UseScope::LongTerm
            || !(1..=MAX_WIRE_INTEGER).contains(&report.revision.number)
            || epochs.validate().is_err()
            || !live()
        {
            return Err(ArtifactError::Stale);
        }
        let run = RunId::try_from(report.revision.entity_id.as_uuid()).map_err(|_| ArtifactError::Verification)?;
        let action = RunId::try_from(report.revision.revision_id.as_uuid()).map_err(|_| ArtifactError::Verification)?;
        let ast = output_ast(report);
        let rendered = match format {
            ReportOutputFormat::Markdown => render_markdown(&ast),
            ReportOutputFormat::Docx => render_docx(&ast),
        }.map_err(|_| ArtifactError::Verification)?;
        let inputs = crate::copy_proof::seal_inputs(&(&report.revision, &report.basis, &report.dependencies, hash(&rendered.bytes)), live)?;
        let format = match format { ReportOutputFormat::Markdown => OutputFormat::Markdown, ReportOutputFormat::Docx => OutputFormat::Docx };
        let fingerprint = serde_json::to_vec(&(inputs.sha256(), format, &root.resource, root.root.identity()))
            .map_err(|_| ArtifactError::Verification)?;
        self.save_file(SaveFile {
            run,
            action,
            scope_revision: &report.revision,
            epochs,
            use_scope: &report.use_scope,
            input_package: action,
            inputs,
            ast: &ast,
            format,
            filename: format!("report-v{}-{}.{}", report.revision.number, action, file_extension(format)),
            input_hash: hash(&fingerprint),
            rendered: Zeroizing::new(rendered.bytes),
            recover_collision: true,
        }, root, live)
    }

    fn save_file(&self, file: SaveFile<'_>, root: &BoundOutputRoot, live: &dyn Fn() -> bool) -> Result<VerifiedArtifact, ArtifactError> {
        let SaveFile { run, action, scope_revision, epochs, use_scope, input_package, inputs, ast, format,
            filename: leaf, input_hash, rendered: expected, recover_collision } = file;
        if expected.is_empty() || expected.len() > 8 << 20 {
            return Err(ArtifactError::Verification);
        }
        let key = format!("{run}:{action}:{}", file_extension(format));
        if !valid_leaf(&leaf) {
            return Err(ArtifactError::InvalidPath);
        }
        let _edit = self.edits.lock().map_err(|_| ArtifactError::Persistence)?;
        if !live() {
            return Err(ArtifactError::Stale);
        }
        let old = self.load(&key, use_scope)?;
        if let Some(mut old) = old.clone().filter(|old| !recover_collision || old.state != SaveState::Collision) {
            if old.request_sha256 != input_hash || old.root_identity != *root.root.identity() {
                return Err(ArtifactError::Stale);
            }
            let Some(mut receipt) = old.receipt.clone() else {
                return Err(ArtifactError::Unknown);
            };
            if receipt.input_binding_sha256.as_ref().is_some_and(|s|s!=inputs.sha256()) {return Err(ArtifactError::Stale)}
            receipt.input_binding_sha256=Some(inputs.sha256().to_owned());
            let pin = root.root.pin()?;
            let (id, actual) = pin
                .read(&receipt.leaf_name)
                .map_err(|_| ArtifactError::Unknown)?;
            if id != receipt.file_identity
                || verify_rendered(format, ast, &expected, &actual)? != receipt.sha256
            {
                return Err(ArtifactError::Unknown);
            }
            let proof=crate::copy_proof::verify_copy(&root.root,&leaf,&id,&expected,live)?;
            if proof.sha256()!=receipt.sha256 {
                return Err(ArtifactError::Unknown);
            }
            if !live() {
                return Err(ArtifactError::Stale);
            }
            receipt.verified_at = (self.clock)();
            if old.state != SaveState::Verified {
                old.state = SaveState::Verified;
                old.receipt = Some(receipt.clone());
                self.persist(&mut old, epochs, live)?;
            }
            if !live() {
                return Err(ArtifactError::Stale);
            }
            return Ok(VerifiedArtifact { receipt });
        }
        let (revision, artifact) = old.map_or_else(|| (0, EntityId::new()), |old| (old.revision, old.artifact));
        let mut row = Record {
            key,
            revision,
            request_sha256: input_hash,
            root_identity: root.root.identity().clone(),
            use_scope: use_scope.clone(),
            state: SaveState::Pending,
            staging_leaf: format!(".memoweave-{}.partial", RunId::new()),
            receipt: None,
            artifact,
        };
        self.persist(&mut row, epochs, live)?;
        let attempt = (|| {
            if !live() {
                return Err(ArtifactError::Stale);
            }
            let mut stage = root.root.pin()?.create(&row.staging_leaf)?;
            stage.write(&expected, live)?;
            let actual = stage.readback()?;
            let sha256 = verify_rendered(format, ast, &expected, &actual)?;
            let mut receipt = ArtifactReceipt {
                artifact: row.artifact,
                run,
                action,
                input_package,
                input_binding_sha256:Some(inputs.sha256().to_owned()),
                native_input_binding_sha256:None,
                scope_revision: scope_revision.clone(),
                format,
                leaf_name: leaf.clone(),
                root_resource: root.resource.clone(),
                file_identity: stage.identity()?,
                sha256,
                bytes: actual.len() as u64,
                verified_at: (self.clock)(),
                created_at: Some((self.clock)()),
            };
            row.receipt = Some(receipt.clone());
            row.state = SaveState::Staged;
            self.persist(&mut row, epochs, live)?;
            #[cfg(feature = "fault-injection")]
            if std::env::var("MEMOWEAVE_ARTIFACT_FAILPOINT").as_deref() == Ok("staged") {
                std::process::exit(75);
            }
            let (id, final_bytes) = stage.commit(&leaf, live)?;
            #[cfg(feature = "fault-injection")]
            if std::env::var("MEMOWEAVE_ARTIFACT_FAILPOINT").as_deref() == Ok("renamed") {
                std::process::exit(75);
            }
            if id != receipt.file_identity
                || verify_rendered(format, ast, &expected, &final_bytes)? != receipt.sha256
            {
                return Err(ArtifactError::Unknown);
            }
            let proof=crate::copy_proof::verify_copy(&root.root,&leaf,&id,&expected,live)?;
            if proof.sha256()!=receipt.sha256 {
                return Err(ArtifactError::Unknown);
            }
            if !live() {
                return Err(ArtifactError::Stale);
            }
            receipt.verified_at = (self.clock)();
            row.receipt = Some(receipt.clone());
            row.state = SaveState::Verified;
            self.persist(&mut row, epochs, live)?;
            if !live() {
                return Err(ArtifactError::Stale);
            }
            Ok(VerifiedArtifact { receipt })
        })();
        if let Err(failure) = &attempt {
            row.state = if recover_collision && matches!(failure, ArtifactError::Collision) { SaveState::Collision } else { SaveState::Unknown };
            let _ = self.persist(&mut row, epochs, &|| true);
        }
        attempt
    }
}

fn file_extension(format: OutputFormat) -> &'static str {
    match format {
        OutputFormat::Markdown => "md",
        OutputFormat::Docx => "docx",
    }
}
