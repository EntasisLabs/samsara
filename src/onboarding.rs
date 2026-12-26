//! Trusted local clones only. The operator supplies an absolute registry path in
//! a protected directory outside Git, never discovered from a checkout or job.
//! Registry JSON is an array of approvals, not a workflow format:
//! `[{"id":"third","root":"/srv/third","commit":"<full lowercase oid>",
//! "workflow":".ci/build.gr","checks":["fmt","clippy","test"]}]`.
//! Trust the local Git installation, metadata and filesystem (no concurrent
//! tampering). This reads source, not a validation of Grapheme or a sandbox:
//! use `commands` for legacy checks or validate each qualified SDK operation
//! against `allowed_checks` after resolving the pinned catalog.
use crate::validation::full_revision;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::LazyLock,
};

pub const MAX_WORKFLOW_BYTES: usize = 64 * 1024;
const MAX_REGISTRY_BYTES: usize = 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    id: String,
    root: PathBuf,
    commit: String,
    workflow: String,
    checks: Vec<String>,
}

#[derive(Debug)]
pub struct Registry(Vec<Approval>);

#[derive(Debug)]
pub struct PinnedWorkflow<'a> {
    approval: &'a Approval,
    blob: String,
    source: String,
}

/// The old grammar names fixed, parameterless operations. Resolve the sealed
/// package once and retain borrowed slices for the original commands API.
pub fn compatibility_argv(id: &str) -> Result<&'static [&'static str]> {
    static PLANS: LazyLock<Vec<crate::automation::Plan>> = LazyLock::new(|| {
        use sha2::{Digest, Sha256};
        let bytes = include_bytes!("compat.json");
        let digest = format!("{:x}", Sha256::digest(bytes));
        let lock = serde_json::json!({"sdk":1,"packages":[{"id":"compat","version":"1.0.0","sha256":digest}]});
        let catalog =
            crate::automation::Catalog::resolve(
                lock.to_string().as_bytes(),
                |_| Ok(bytes.to_vec()),
            )
            .expect("invalid embedded compatibility package");
        catalog
            .operations()
            .map(|op| {
                catalog
                    .lower(&op.name, &BTreeMap::new())
                    .expect("compatibility operations must require no arguments")
            })
            .collect()
    });
    static ARGV: LazyLock<BTreeMap<&str, Vec<&str>>> = LazyLock::new(|| {
        PLANS
            .iter()
            .map(|op| {
                (
                    op.operation.as_str(),
                    op.argv.iter().map(String::as_str).collect(),
                )
            })
            .collect()
    });
    ARGV.get(id)
        .map(Vec::as_slice)
        .context("unknown compatibility check")
}

fn argv(id: &str) -> Result<&'static [&'static str]> {
    ensure!(
        matches!(id, "fmt" | "clippy" | "test"),
        "unknown Rust check"
    );
    compatibility_argv(id)
}

fn sdk_id(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl PinnedWorkflow<'_> {
    pub fn id(&self) -> &str {
        &self.approval.id
    }
    pub fn root(&self) -> &Path {
        &self.approval.root
    }
    pub fn commit(&self) -> &str {
        &self.approval.commit
    }
    pub fn workflow(&self) -> &str {
        &self.approval.workflow
    }
    pub fn blob(&self) -> &str {
        &self.blob
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn allowed_checks(&self) -> &[String] {
        &self.approval.checks
    }

    /// Ordered argv vectors, including the executable. Never evaluate as shell.
    pub fn commands(&self, ids: &[&str]) -> Result<Vec<&'static [&'static str]>> {
        ensure!(!ids.is_empty(), "empty check selection");
        let mut seen = HashSet::new();
        ids.iter()
            .map(|&id| {
                ensure!(
                    seen.insert(id) && self.allowed_checks().iter().any(|s| s == id),
                    "duplicate or forbidden check"
                );
                argv(id)
            })
            .collect()
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && !matches!(name, "." | "..")
        && !name.eq_ignore_ascii_case(".git")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

/// Read bounded operator state with the same trust boundary as the registry.
/// Callers supply fixed paths, never paths taken from a workflow.
pub fn operator_file(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        path.is_absolute() && path.symlink_metadata()?.is_file(),
        "expected absolute regular operator file"
    );
    let path = path.canonicalize()?;
    for dir in path.ancestors().skip(1) {
        ensure!(
            !dir.join(".git").try_exists()? && dir.file_name().is_none_or(|n| n != ".git"),
            "registry inside Git checkout"
        );
    }
    let file = File::open(&path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_REGISTRY_BYTES as u64,
        "invalid operator file or size"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = Command::new("/usr/bin/id").arg("-u").env_clear().output()?;
        ensure!(
            uid.status.success()
                && String::from_utf8(uid.stdout)?.trim() == meta.uid().to_string()
                && meta.mode() & 0o022 == 0
                && meta.nlink() == 1,
            "operator file must be operator-owned, private to writes and unlinked elsewhere"
        );
    }
    let mut data = Vec::new();
    file.take(MAX_REGISTRY_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= MAX_REGISTRY_BYTES, "oversized operator file");
    Ok(data)
}

impl Registry {
    /// Load once from the operator's file. Reload to apply changes/revocations.
    pub fn load(path: &Path) -> Result<Self> {
        let data = operator_file(path)?;
        let path = path.canonicalize()?;
        let mut entries: Vec<Approval> = serde_json::from_slice(&data)?;
        let mut ids = HashSet::new();
        for entry in &mut entries {
            ensure!(
                valid_name(&entry.id) && ids.insert(&entry.id),
                "invalid or duplicate repository id"
            );
            ensure!(
                full_revision(&entry.commit),
                "expected full lowercase commit"
            );
            ensure!(
                entry.workflow.len() <= 1024
                    && entry.workflow.ends_with(".gr")
                    && entry.workflow.split('/').all(valid_name),
                "unsafe workflow path"
            );
            ensure!(!entry.checks.is_empty(), "missing allowed checks");
            let mut checks = HashSet::new();
            let qualified = entry.checks[0].contains('/');
            for check in &entry.checks {
                ensure!(
                    qualified == check.contains('/'),
                    "cannot mix package and legacy grants"
                );
                if let Some((package, operation)) = check.split_once('/') {
                    ensure!(
                        check.len() <= 112
                            && package != "catalog"
                            && sdk_id(package)
                            && sdk_id(operation),
                        "invalid qualified check"
                    );
                } else {
                    argv(check)?;
                }
                ensure!(checks.insert(check), "duplicate allowed check");
            }
            ensure!(
                entry.root.is_absolute(),
                "expected absolute local clone root"
            );
            entry.root = entry.root.canonicalize().context("resolve clone root")?;
            ensure!(
                !path.starts_with(&entry.root)
                    && entry.root.join(".git").symlink_metadata()?.is_dir(),
                "expected independent local clone outside registry"
            );
        }
        Ok(Self(entries))
    }

    pub fn pin(&self, id: &str, commit: &str) -> Result<PinnedWorkflow<'_>> {
        let approval = self
            .0
            .iter()
            .find(|a| a.id == id && a.commit == commit)
            .context("repository or commit not approved")?;
        let root = &approval.root;
        let format = git(root, &["rev-parse", "--show-object-format"], 32)?;
        ensure!(
            matches!((format.trim(), commit.len()), ("sha1", 40) | ("sha256", 64)),
            "wrong object id length"
        );
        ensure!(
            git(root, &["cat-file", "-t", commit], 32)?.trim() == "commit",
            "not a commit"
        );
        let entry = git(
            root,
            &["ls-tree", "-z", commit, "--", &approval.workflow],
            2048,
        )?;
        let (header, path) = entry.split_once('\t').context("missing workflow")?;
        ensure!(
            path.strip_suffix('\0') == Some(&approval.workflow),
            "workflow path mismatch"
        );
        let blob = header
            .strip_prefix("100644 blob ")
            .or_else(|| header.strip_prefix("100755 blob "))
            .context("workflow must be a regular blob")?;
        ensure!(
            full_revision(blob) && blob.len() == commit.len(),
            "invalid workflow oid"
        );
        let size: usize = git(root, &["cat-file", "-s", blob], 32)?.trim().parse()?;
        ensure!(
            (1..=MAX_WORKFLOW_BYTES).contains(&size),
            "invalid workflow size"
        );
        let source = git(root, &["cat-file", "blob", blob], size)?;
        ensure!(
            source.len() == size && !source.trim().is_empty() && !source.contains('\0'),
            "invalid workflow text"
        );
        Ok(PinnedWorkflow {
            approval,
            blob: blob.to_owned(),
            source,
        })
    }
}

// Do not inherit Git redirects, consult replace refs, fetch missing objects,
// run checkout filters, or trust size metadata as the only allocation bound.
fn git(root: &Path, args: &[&str], limit: usize) -> Result<String> {
    let mut child = Command::new("git")
        .current_dir(root)
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "--git-dir=.git",
            "--no-replace-objects",
            "--literal-pathspecs",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > limit {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    ensure!(
        status.success() && bytes.len() <= limit,
        "git {} failed or exceeded output bound",
        args[0]
    );
    String::from_utf8(bytes).context("non-UTF-8 Git output")
}
