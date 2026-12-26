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
            max_payload: LOG_PREFIX,
            max_bytes: 256 << 20,
        },
        Quota {
            max_entries: 512,
            max_payload: 4096,
            max_bytes: 4 << 20,
        },
    )?)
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
            graph,
            run,
            namespace: Namespace::new(graph, pin).ok(),
        })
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
