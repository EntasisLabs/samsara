//! Immutable step evidence. Only a successful Stasis checkpoint publishes references.
use super::{Graph, Progress, Record, capture::LOG_PREFIX, planner};
use anyhow::{Context, Result, ensure};
use rust_ci_engine::{
    onboarding::PinnedWorkflow,
    storage::{Attempt, CacheKey, Quota, Store},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    os::unix::fs::DirBuilderExt,
    process::Command,
};

const MAX_ARTIFACT_PAYLOAD: usize = 32 << 20;
const MAX_TOTAL_ARTIFACT_BYTES: u64 = 512 << 20;

fn dir_bytes(path: &std::path::Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| {
            e.metadata()
                .map(|m| if m.is_dir() { dir_bytes(&e.path()) } else { m.len() })
                .unwrap_or(0)
        })
        .sum()
}

fn prune_completed_artifact_runs(base: &std::path::Path, current_run: &str) {
    let Ok(lock) = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .open(base.join(".gc.lock"))
    else {
        return;
    };
    if lock.lock().is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    let mut total = 0u64;
    let mut completed: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let bytes = dir_bytes(&path);
        total = total.saturating_add(bytes);
        let name = entry.file_name();
        if name.to_string_lossy() == current_run || path.join(".active").exists() {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        completed.push((mtime, bytes, path));
    }
    if total <= MAX_TOTAL_ARTIFACT_BYTES {
        return;
    }
    completed.sort_by_key(|(mtime, _, _)| *mtime);
    for (_, bytes, path) in completed {
        if total <= MAX_TOTAL_ARTIFACT_BYTES {
            break;
        }
        if fs::remove_dir_all(&path).is_ok() {
            total = total.saturating_sub(bytes);
        }
    }
}

fn store(create: bool) -> Result<Store> {
    let root = env::current_dir()?.join("graph-store");
    if create
        && let Err(e) = fs::DirBuilder::new().mode(0o700).create(&root)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    Ok(Store::open(
        &root,
        Quota {
            max_entries: 4096,
            max_payload: MAX_ARTIFACT_PAYLOAD,
            max_bytes: 512 << 20,
        },
        Quota {
            max_entries: 512,
            max_payload: 4096,
            max_bytes: 4 << 20,
        },
    )?)
}

fn artifact_store(run: &str, create: bool) -> Result<Store> {
    ensure!(
        !run.is_empty()
            && run.len() <= 128
            && run
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')),
        "invalid run id for artifact store"
    );
    let base = env::current_dir()?.join("graph-artifacts");
    if create
        && let Err(e) = fs::DirBuilder::new().mode(0o700).create(&base)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let root = base.join(run);
    if create
        && let Err(e) = fs::DirBuilder::new().mode(0o700).create(&root)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    if create {
        let _ = fs::write(root.join(".active"), b"1");
        prune_completed_artifact_runs(&base, run);
    }
    Ok(Store::open(
        &root,
        Quota {
            max_entries: 4096,
            max_payload: MAX_ARTIFACT_PAYLOAD,
            max_bytes: 512 << 20,
        },
        Quota {
            max_entries: 64,
            max_payload: 4096,
            max_bytes: 1 << 20,
        },
    )?)
}

pub(super) fn artifact_storage_name(attempt_number: u32, rel_path: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(rel_path.as_bytes()));
    format!("{attempt_number}-art-{}", &digest[..16])
}

pub(super) fn media_type_for(rel_path: &str) -> &'static str {
    let lower = rel_path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".glb") {
        "model/gltf-binary"
    } else if lower.ends_with(".gltf") {
        "model/gltf+json"
    } else if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".md") {
        "text/markdown"
    } else if lower.ends_with(".txt") || lower.ends_with(".log") {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}
fn hash(value: impl serde::Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&value)?)))
}

#[derive(serde::Serialize)]
struct Namespace {
    trust: String,
    tools: String,
    inputs: String,
}
impl Namespace {
    fn new(graph: &Graph, pin: &PinnedWorkflow<'_>) -> Result<Self> {
        if let Some(inventory) = &graph.inventory {
            return Ok(Self {
                trust: hash(("packages-v1", pin.allowed_checks(), pin.root()))?,
                tools: inventory.clone(),
                inputs: hash(graph)?,
            });
        }
        let version = |program: &str| -> Result<Vec<u8>> {
            let out = Command::new(program).arg("-vV").output()?;
            ensure!(out.status.success(), "unknown toolchain");
            Ok(out.stdout)
        };
        Ok(Self {
            trust: hash((
                "native-trusted-v1",
                pin.root(),
                pin.workflow(),
                pin.allowed_checks(),
            ))?,
            tools: hash((
                env::consts::OS,
                env::consts::ARCH,
                version("rustc")?,
                version("cargo")?,
                env::var("CI_IMAGE_REVISION").ok(),
            ))?,
            // Verified Git tree (including Cargo.lock), workflow and exact plan.
            inputs: hash((
                graph,
                "offline,jobs=5,dev-debug=0",
                env::var("RUSTFLAGS").ok(),
                env::var("CARGO_BUILD_TARGET").ok(),
            ))?,
        })
    }
    fn observe(
        &self,
        store: &Store,
        graph: &Graph,
        job: &str,
        step: &planner::PlannedStep,
    ) -> Result<&'static str> {
        let argv: Vec<_> = step.argv.iter().map(String::as_str).collect();
        let key = CacheKey::new(
            &graph.repo,
            &self.trust,
            &self.tools,
            &hash((&self.inputs, job, &step.id))?,
            &argv,
        )?;
        // A coverage marker, not output or a verdict. Consult only AFTER execution.
        let marker = b"observed-v1";
        match store.cache_get(&key)? {
            Some(data) if data == marker => Ok("hit"),
            Some(_) => Ok("error"),
            None => {
                store.cache_put(&key, marker)?;
                Ok("miss")
            }
        }
    }
}

pub(super) struct Publisher<'a> {
    store: Store,
    artifacts: Store,
    graph: &'a Graph,
    run: &'a str,
    namespace: Option<Namespace>,
}
pub(super) fn fingerprint(graph: &Graph, pin: &PinnedWorkflow<'_>) -> Option<String> {
    hash(Namespace::new(graph, pin).ok()?).ok()
}
impl<'a> Publisher<'a> {
    pub(super) fn for_worker(&self, node: &str, fingerprint: Option<&str>) -> Result<Self> {
        let mut publisher = Self {
            store: store(true)?,
            artifacts: artifact_store(self.run, true)?,
            graph: self.graph,
            run: self.run,
            namespace: None,
        };
        if let (Some(ns), Some(fp)) = (&self.namespace, fingerprint) {
            ensure!(fp.len() == 64 && fp.bytes().all(|c| c.is_ascii_hexdigit()));
            publisher.namespace = Some(Namespace {
                trust: hash(("fleet-v1", node, &ns.trust))?,
                tools: fp.into(),
                inputs: ns.inputs.clone(),
            });
        }
        Ok(publisher)
    }

    pub(super) fn new(graph: &'a Graph, pin: &PinnedWorkflow<'_>, run: &'a str) -> Result<Self> {
        Ok(Self {
            store: store(true)?,
            artifacts: artifact_store(run, true)?,
            graph,
            run,
            namespace: Namespace::new(graph, pin).ok(),
        })
    }
    pub(super) fn mark_complete(&self) {
        if let Ok(cwd) = env::current_dir() {
            let base = cwd.join("graph-artifacts");
            let _ = fs::remove_file(base.join(self.run).join(".active"));
            prune_completed_artifact_runs(&base, "");
        }
    }

    pub(super) fn publish(
        &self,
        record: &mut Record,
        spec: &planner::PlannedJob,
        reason: &str,
        data: &[u8],
    ) -> Result<()> {
        let position = record.steps.len().checked_sub(1).context("missing step")?;
        let planned = spec.steps.get(position).context("missing plan step")?;
        let step = &mut record.steps[position];
        ensure!(step.check == planned.id, "plan step mismatch");
        let id = Attempt {
            run_id: self.run,
            job_id: &record.attempt.id,
            attempt: record.native_attempt,
        };
        let name = format!("{}-{}", record.attempt.number, step.check);
        let log = self.store.put_log(id, &name, data, LOG_PREFIX)?;
        let result = serde_json::to_vec(&json!({
            "version": 1, "run": self.run, "repo": self.graph.repo, "commit": self.graph.commit,
            "attempt": record.attempt, "native_attempt": record.native_attempt,
            "check": step.check, "state": reason, "exit": step.exit,
            "elapsed_ms": step.elapsed_ms, "log_ref": log
        }))?;
        step.result_ref = Some(self.store.put_result(id, &name, &result)?);
        step.log_ref = Some(log);
        step.cache = Some(
            self.namespace
                .as_ref()
                .and_then(|ns| ns.observe(&self.store, self.graph, &spec.id, planned).ok())
                .unwrap_or("error")
                .into(),
        );
        Ok(())
    }

    /// Publish every declared `produces` file from `src_dir` into the verified artifact store.
    pub(super) fn publish_artifacts_from(
        &self,
        record: &mut Record,
        spec: &planner::PlannedJob,
        src_dir: &std::path::Path,
    ) -> Result<()> {
        if spec.produces.is_empty() {
            return Ok(());
        }
        let id = Attempt {
            run_id: self.run,
            job_id: &record.attempt.id,
            attempt: record.native_attempt,
        };
        for rel_path in &spec.produces {
            ensure!(
                rust_ci_engine::automation::valid_rel_path(rel_path, &[]),
                "invalid produces path {rel_path:?}"
            );
            let full = src_dir.join(rel_path);
            let meta = fs::symlink_metadata(&full)
                .with_context(|| format!("missing produced artifact {rel_path}"))?;
            ensure!(meta.is_file(), "produced artifact must be a regular file: {rel_path}");
            let bytes = fs::read(&full)?;
            let name = artifact_storage_name(record.attempt.number, rel_path);
            let reference = self.artifacts.put_artifact(id, &name, &bytes)?;
            record.artifacts.push(super::PublishedArtifact {
                rel_path: rel_path.clone(),
                media_type: media_type_for(rel_path).into(),
                reference,
            });
        }
        Ok(())
    }

    fn ancestors_of(plan: &planner::GraphPlan, job_id: &str) -> std::collections::BTreeSet<String> {
        let mut seen = std::collections::BTreeSet::new();
        let mut stack: Vec<&str> = plan
            .jobs
            .iter()
            .find(|j| j.id == job_id)
            .map(|j| j.needs.iter().map(String::as_str).collect())
            .unwrap_or_default();
        while let Some(id) = stack.pop() {
            if seen.insert(id.to_string())
                && let Some(job) = plan.jobs.iter().find(|j| j.id == id)
            {
                for dep in &job.needs {
                    stack.push(dep.as_str());
                }
            }
        }
        seen
    }

    /// Find the latest succeeded ancestor PublishedArtifact matching `rel_path`.
    pub(super) fn find_upstream_artifact<'b>(
        plan: &planner::GraphPlan,
        progress: &'b Progress,
        consumer_id: &str,
        rel_path: &str,
    ) -> Result<&'b super::PublishedArtifact> {
        let ancestors = Self::ancestors_of(plan, consumer_id);
        progress
            .history
            .iter()
            .rev()
            .filter(|r| r.state == "Succeeded" && ancestors.contains(&r.attempt.id))
            .flat_map(|r| r.artifacts.iter())
            .find(|a| a.rel_path == rel_path)
            .with_context(|| format!("missing upstream produced artifact {rel_path}"))
    }

    /// Stage every declared `consumes` artifact from verified upstream records into `dest_dir`.
    pub(super) fn stage_consumed(
        &self,
        plan: &planner::GraphPlan,
        progress: &Progress,
        spec: &planner::PlannedJob,
        dest_dir: &std::path::Path,
    ) -> Result<()> {
        for rel_path in &spec.consumes {
            ensure!(
                rust_ci_engine::automation::valid_rel_path(rel_path, &[]),
                "invalid consumes path {rel_path:?}"
            );
            let art = Self::find_upstream_artifact(plan, progress, &spec.id, rel_path)?;
            let bytes = self.artifacts.read_artifact(&art.reference)?;
            let out = dest_dir.join(rel_path);
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&out, &bytes)?;
        }
        Ok(())
    }

    /// Collect verified PublishedArtifact references for all consumed paths (used by pure review gates).
    pub(super) fn collect_consumed_refs(
        plan: &planner::GraphPlan,
        progress: &Progress,
        spec: &planner::PlannedJob,
    ) -> Result<Vec<super::PublishedArtifact>> {
        let mut out = Vec::new();
        for rel_path in &spec.consumes {
            out.push(Self::find_upstream_artifact(plan, progress, &spec.id, rel_path)?.clone());
        }
        Ok(out)
    }
}

pub(super) fn retrieve_artifact(
    run: &str,
    graph: Graph,
    progress: Progress,
    job: &str,
    number: u32,
    rel_path: &str,
) -> Result<()> {
    let registry = super::registry()?;
    let pin = registry.pin(&graph.repo, &graph.commit)?;
    let (fresh, _, _) = super::compile(&pin, graph.limit)?;
    ensure!(fresh == graph, "pinned plan drift");
    let record = progress
        .history
        .iter()
        .find(|r| r.attempt.id == job && r.attempt.number == number)
        .context("unknown graph attempt")?;
    let artifact = record
        .artifacts
        .iter()
        .find(|a| a.rel_path == rel_path)
        .with_context(|| format!("unknown artifact {rel_path}"))?;
    ensure!(
        artifact.reference.path.starts_with(&format!("v1/{run}/")),
        "artifact run mismatch"
    );
    let store = artifact_store(run, false)?;
    let bytes = store.read_artifact(&artifact.reference)?;
    std::io::stdout().lock().write_all(&bytes)?;
    Ok(())
}

pub(super) fn retrieve(
    run: &str,
    graph: Graph,
    progress: Progress,
    op: &str,
    job: &str,
    number: u32,
    check: &str,
) -> Result<()> {
    let registry = super::registry()?;
    let pin = registry.pin(&graph.repo, &graph.commit)?;
    let (fresh, _, _) = super::compile(&pin, graph.limit)?;
    ensure!(fresh == graph, "pinned plan drift");
    let record = progress
        .history
        .iter()
        .find(|r| r.attempt.id == job && r.attempt.number == number)
        .context("unknown graph attempt")?;
    let step = record
        .steps
        .iter()
        .find(|s| s.check == check)
        .context("unknown graph step")?;
    let prefix = format!("v1/{run}/{job}/{}", record.native_attempt);
    let name = format!("{number}-{check}");
    let store = store(false)?;
    let bytes = if op == "graph-log" {
        let reference = step.log_ref.as_ref().context("no published log")?;
        ensure!(
            reference.uri == format!("{prefix}/log/{name}"),
            "log identity mismatch"
        );
        store.read_log(reference)?
    } else {
        let reference = step.result_ref.as_ref().context("no published result")?;
        ensure!(
            reference.path == format!("{prefix}/result/{name}"),
            "result identity mismatch"
        );
        store.read_result(reference)?
    };
    std::io::stdout().lock().write_all(&bytes)?;
    Ok(())
}

#[test]
fn legacy_steps_round_trip_without_claiming_publication() -> Result<()> {
    let old = json!({"check":"test","log":"legacy.log","exit":0,"elapsed_ms":1});
    let step: super::Step = serde_json::from_value(old.clone())?;
    assert_eq!(serde_json::to_value(step)?, old);
    Ok(())
}
