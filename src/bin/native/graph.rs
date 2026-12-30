//! One Stasis grant owns a run. Only grant-checked progress updates can reserve
//! or settle work; directories and process exit codes alone are never authority.
#[path = "capture.rs"]
mod capture;
#[path = "evidence.rs"]
mod evidence;
#[path = "fleet.rs"]
pub(super) mod fleet;
use super::{planner, source, verify_unit};
use anyhow::{Context, Result, ensure};
use rust_ci_engine::{
    contract::{ArtifactReference, LogReference},
    dag::{self, Attempt, Outcome, Snapshot, State},
    onboarding::{PinnedWorkflow, Registry, operator_file},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use stasis::prelude::*;
use std::{
    collections::BTreeSet,
    env, fs,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, StasisJob)]
#[stasis_job(name="ci.graph",version=1,output=String,queue="graphs")]
struct Graph {
    repo: String,
    commit: String,
    root: PathBuf,
    workflow: String,
    blob: String,
    limit: usize,
    conditions: std::collections::BTreeMap<String, dag::Condition>,
    plan: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inventory: Option<String>,
}

fn registry() -> Result<Registry> {
    Registry::load(&env::current_dir()?.join("registry.json"))
}

type Inventory = std::collections::BTreeMap<String, rust_ci_engine::universal::Slot>;

fn inventory(graph: &Graph) -> Result<Option<Inventory>> {
    let Some(hash) = &graph.inventory else {
        return Ok(None);
    };
    let bytes = operator_file(&env::current_dir()?.join("workers.json"))?;
    ensure!(
        rust_ci_engine::universal::digest(&bytes) == *hash,
        "worker inventory drift"
    );
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn compatible(
    slots: Option<&Inventory>,
    node: &str,
    job: &planner::PlannedJob,
    local: bool,
) -> bool {
    slots.is_none_or(|slots| {
        slots.get(node).is_some_and(|slot| {
            job.steps.iter().all(|step| {
                let tool = &step.argv[0];
                let has_tool = if local {
                    slot.executable(tool).is_some()
                } else {
                    slot.offers(tool)
                };
                has_tool && slot.has_traits(&step.requires_traits)
            })
        })
    })
}

fn packages(pin: &PinnedWorkflow<'_>) -> bool {
    pin.allowed_checks().iter().any(|c| c.contains('/'))
}

fn authorize(pin: &PinnedWorkflow<'_>, plan: &planner::GraphPlan) -> Result<()> {
    ensure!(plan.jobs.len() <= 64, "too many jobs");
    if packages(pin) {
        ensure!(
            planner::package_graph(pin.commit(), pin.source(), pin.allowed_checks())?.0 == *plan,
            "package plan drift"
        );
        return Ok(());
    }
    for job in &plan.jobs {
        ensure!(
            (1..=10).contains(&job.max_attempts),
            "invalid attempt budget"
        );
        let checks: Vec<_> = job.steps.iter().map(|s| s.id.as_str()).collect();
        let approved = pin.commands(&checks)?;
        ensure!(
            job.steps.len() == approved.len()
                && job
                    .steps
                    .iter()
                    .zip(approved)
                    .all(|(step, argv)| step.argv == argv),
            "argv mismatch for {}",
            job.id
        );
    }
    Ok(())
}

fn compile(
    pin: &PinnedWorkflow<'_>,
    limit: usize,
) -> Result<(Graph, planner::GraphPlan, dag::Plan)> {
    ensure!((1..=4).contains(&limit), "limit must be 1..4");
    let (plan, dag, inventory) = if packages(pin) {
        let (plan, dag) = planner::package_graph(pin.commit(), pin.source(), pin.allowed_checks())?;
        ensure!(plan.jobs.len() <= 64, "too many jobs");
        let bytes = operator_file(&env::current_dir()?.join("workers.json"))?;
        serde_json::from_slice::<Inventory>(&bytes)?;
        (plan, dag, Some(rust_ci_engine::universal::digest(&bytes)))
    } else {
        let (plan, dag) = planner::compile_conditional_graph("rust", pin.source())?;
        authorize(pin, &plan)?;
        (plan, dag, None)
    };
    source::verify(pin, None)?;
    Ok((
        Graph {
            repo: pin.id().into(),
            commit: pin.commit().into(),
            root: pin.root().into(),
            workflow: pin.workflow().into(),
            blob: pin.blob().into(),
            limit,
            conditions: dag.conditions().clone(),
            inventory,
            plan: serde_json::to_value(&plan)?,
        },
        plan,
        dag,
    ))
}

pub(super) async fn cli(rt: &StasisRuntime, args: &[String]) -> Result<()> {
    match args {
        [op, repo, commit, limit] if op == "graph-submit" => {
            let registry = registry()?;
            let pin = registry.pin(repo, commit)?;
            let (graph, plan, _) = compile(&pin, limit.parse()?)?;
            let mut builder = rt.enqueue_job(graph);
            if plan.jobs.iter().any(|j| j.review.is_some()) {
                builder = builder.retry(RetryPolicy::exponential(1000));
            }
            println!("{}", builder.submit().await?.id());
        }
        [op, name, hosts @ ..] if op == "graph-fleet" => {
            fleet::coordinate(rt, name, hosts, false).await?
        }
        [op, name, hosts @ ..] if op == "graph-local" => {
            fleet::coordinate(rt, name, hosts, true).await?
        }
        [op, worker] if op == "graph-work" => {
            verify_unit(worker)?;
            rt.register_consumer(Runner(worker.clone()))?;
            println!(
                "{}",
                json!({"processed":rt.process_once("graphs",worker).await?})
            );
        }
        [op, id, job, number, check] if op == "graph-log" || op == "graph-result" => {
            let row = rt
                .attach_job::<Graph>(id)
                .await?
                .job()
                .await?
                .context("unknown graph")?;
            let graph = serde_json::from_value(
                serde_json::from_str::<Value>(&row.payload_ref)?["payload"].take(),
            )?;
            evidence::retrieve(
                id,
                graph,
                resume(row.progress_json.as_deref())?,
                op,
                job,
                number.parse()?,
                check,
            )?;
        }
        [op, id, job, number, rel_path] if op == "graph-artifact" => {
            let row = rt
                .attach_job::<Graph>(id)
                .await?
                .job()
                .await?
                .context("unknown graph")?;
            let graph = serde_json::from_value(
                serde_json::from_str::<Value>(&row.payload_ref)?["payload"].take(),
            )?;
            evidence::retrieve_artifact(
                id,
                graph,
                resume(row.progress_json.as_deref())?,
                job,
                number.parse()?,
                rel_path,
            )?;
        }
        [op, id, job_id, verdict, rest @ ..] if op == "graph-review" => {
            let approved = match verdict.as_str() {
                "approve" => true,
                "reject" => false,
                _ => anyhow::bail!("expected approve or reject"),
            };
            let mut reviewer = None;
            let mut note = None;
            let mut iter = rest.iter();
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--reviewer" => {
                        reviewer = Some(iter.next().context("missing --reviewer value")?.clone());
                    }
                    "--note" => {
                        note = Some(iter.next().context("missing --note value")?.clone());
                    }
                    other => anyhow::bail!("unknown review flag {other}"),
                }
            }
            let row = rt
                .attach_job::<Graph>(id)
                .await?
                .job()
                .await?
                .context("unknown graph")?;
            let progress = resume(row.progress_json.as_deref())?;
            let Some(&State::AwaitingReview(number)) = progress.snapshot.jobs.get(job_id) else {
                anyhow::bail!("job {job_id} in {id} is not awaiting review");
            };
            write_review_decision(
                id,
                job_id,
                number,
                &StoredReviewDecision {
                    approved,
                    reviewer: reviewer.clone(),
                    note: note.clone(),
                },
            )?;
            // If review polling previously exhausted Stasis retries and dead-lettered
            // the run, replay it back to Enqueued so the recorded verdict settles it.
            let _ = rt.replay_dead_letter(id).await?;
            println!(
                "{}",
                json!({
                    "run": id,
                    "job": job_id,
                    "attempt": number,
                    "decision": if approved { "approved" } else { "rejected" },
                    "reviewer": reviewer,
                    "note": note,
                })
            );
        }
        [op, id] if op == "graph-status" || op == "graph-cancel" => {
            let handle = rt.attach_job::<Graph>(id).await?;
            if op == "graph-cancel" {
                handle.cancel().await?;
            }
            let job = handle.job().await?.context("unknown graph")?;
            let mut progress = resume(job.progress_json.as_deref())?;
            // Stasis revokes the grant atomically on cancel. Project outstanding
            // attempts as cancelled without allowing the retired writer back in.
            if job.state == JobState::Canceled {
                progress.snapshot.cancelled = true;
                progress.retire("Cancelled", Outcome::Cancelled);
            } else if matches!(job.state, JobState::Failed | JobState::DeadLetter) {
                progress.retire("Interrupted", Outcome::Failed);
            }
            println!(
                "{}",
                json!({"id":id,"state":job.state,"worker":job.lease_owner,"epoch":job.execution_epoch,"error":job.last_error,"attempts":handle.attempts().await?,"progress":progress,"submission":serde_json::from_str::<Value>(&job.payload_ref)?["payload"]})
            );
        }
        _ => anyhow::bail!(
            "graph-submit REPO FULL_OID LIMIT | graph-work NAME | graph-fleet/graph-local NAME NODE... | graph-status ID | graph-cancel ID | graph-log/graph-result ID JOB DAG_ATTEMPT CHECK | graph-artifact ID JOB DAG_ATTEMPT REL_PATH | graph-review ID JOB approve|reject [--reviewer NAME] [--note TEXT]"
        ),
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PublishedArtifact {
    pub rel_path: String,
    pub media_type: String,
    pub reference: ArtifactReference,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ReviewDecision {
    pub mode: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredReviewDecision {
    pub approved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn review_file(run_id: &str, job_id: &str, attempt: u32) -> Result<PathBuf> {
    let valid_part = |s: &str| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            && !matches!(s, "." | "..")
    };
    ensure!(valid_part(run_id) && valid_part(job_id) && attempt > 0, "invalid review key");
    Ok(env::current_dir()?
        .join("reviews")
        .join(run_id)
        .join(format!("{job_id}-{attempt}.json")))
}

pub(super) fn load_review_decision(
    run_id: &str,
    job_id: &str,
    attempt: u32,
) -> Result<Option<StoredReviewDecision>> {
    let path = review_file(run_id, job_id, attempt)?;
    if !path.exists() {
        return Ok(None);
    }
    let bytes = operator_file(&path)?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn write_review_decision(
    run_id: &str,
    job_id: &str,
    attempt: u32,
    decision: &StoredReviewDecision,
) -> Result<()> {
    use std::io::ErrorKind;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let path = review_file(run_id, job_id, attempt)?;
    if let Some(existing) = load_review_decision(run_id, job_id, attempt)? {
        ensure!(existing == *decision, "conflicting review decision already recorded");
        return Ok(());
    }
    let root = env::current_dir()?.join("reviews");
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&root)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let run_dir = root.join(run_id);
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&run_dir)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let tmp = run_dir.join(format!(".{job_id}-{attempt}-{}.tmp", std::process::id()));
    let bytes = serde_json::to_vec_pretty(decision)?;
    fs::write(&tmp, &bytes)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    let link_res = fs::hard_link(&tmp, &path);
    let _ = fs::remove_file(&tmp);
    match link_res {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            let existing = load_review_decision(run_id, job_id, attempt)?
                .context("review decision disappeared during conflict check")?;
            ensure!(existing == *decision, "conflicting review decision already recorded");
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

fn settle_pending_reviews(
    run_id: &str,
    dag: &dag::Plan,
    progress: &mut Progress,
) -> Result<bool> {
    let pending: Vec<Attempt> = progress
        .snapshot
        .jobs
        .iter()
        .filter_map(|(id, state)| match state {
            State::AwaitingReview(n) => Some(Attempt {
                id: id.clone(),
                number: *n,
            }),
            _ => None,
        })
        .collect();
    let mut changed = false;
    for attempt in pending {
        let Some(decision) = load_review_decision(run_id, &attempt.id, attempt.number)? else {
            continue;
        };
        progress.snapshot = dag
            .settle_review(&progress.snapshot, &attempt, decision.approved)
            .map_err(anyhow::Error::msg)?;
        if let Some(record) = progress
            .history
            .iter_mut()
            .rev()
            .find(|r| r.attempt == attempt)
        {
            record.state = if decision.approved {
                "Succeeded".into()
            } else {
                "Failed".into()
            };
            let mode = record
                .review
                .as_ref()
                .map(|r| r.mode.clone())
                .unwrap_or_else(|| "manual".into());
            record.review = Some(ReviewDecision {
                mode,
                status: if decision.approved {
                    "approved".into()
                } else {
                    "rejected".into()
                },
                reviewer: decision.reviewer,
                note: decision.note,
            });
        }
        changed = true;
    }
    Ok(changed)
}

#[derive(Default, Serialize, Deserialize)]
struct Progress {
    snapshot: Snapshot,
    skipped: BTreeSet<String>,
    history: Vec<Record>,
}
#[derive(Serialize, Deserialize)]
struct Record {
    attempt: Attempt,
    worker: String,
    native_attempt: u32,
    dir: PathBuf,
    state: String,
    steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    artifacts: Vec<PublishedArtifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review: Option<ReviewDecision>,
}
#[derive(Serialize, Deserialize)]
struct Step {
    check: String,
    log: PathBuf,
    exit: Option<i32>,
    elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    log_ref: Option<LogReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result_ref: Option<ArtifactReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache: Option<String>,
}
fn resume(raw: Option<&str>) -> Result<Progress> {
    Ok(raw
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default())
}
impl Progress {
    fn retire(&mut self, reason: &str, outcome: Outcome) {
        for record in &mut self.history {
            let a = &record.attempt;
            if self.snapshot.jobs.get(&a.id) == Some(&State::Running(a.number)) {
                self.snapshot
                    .jobs
                    .insert(a.id.clone(), State::Finished(a.number, outcome));
                record.state = reason.into();
            }
        }
    }
}

enum RunOutcome {
    Complete(String),
    AwaitingReview,
    UnsupportedTransport,
}

struct Runner(String);
#[async_trait]
impl JobConsumer<Graph> for Runner {
    async fn consume(&self, graph: Graph, c: JobContext) -> JobResult<String> {
        #[cfg(not(test))]
        verify_unit(&self.0).map_err(|e| JobConsumeError::Fatal(e.to_string()))?;
        match run(&self.0, graph, &c).await {
            Ok(RunOutcome::Complete(out)) => Ok(out),
            Ok(RunOutcome::AwaitingReview) => Err(JobConsumeError::Retry {
                after: Some(Duration::ZERO),
                message: "awaiting review".into(),
            }),
            Ok(RunOutcome::UnsupportedTransport) => Err(JobConsumeError::Retry {
                after: Some(Duration::from_secs(1)),
                message: "unsupported transport for declared artifacts".into(),
            }),
            Err(e) => Err(JobConsumeError::Fatal(format!("{e:#}"))),
        }
    }
}

async fn run(worker: &str, graph: Graph, c: &JobContext) -> Result<RunOutcome> {
    c.heartbeat().await?;
    let registry = registry()?;
    let pin = registry.pin(&graph.repo, &graph.commit)?;
    let (fresh, plan, dag) = compile(&pin, graph.limit)?;
    ensure!(fresh == graph, "pinned plan drift");
    let rt = crate::store::open().await?;
    let job = rt
        .attach_job::<Graph>(&c.job_id)
        .await?
        .job()
        .await?
        .context("missing graph")?;
    let mut progress = resume(job.progress_json.as_deref())?;
    progress.retire("Interrupted", Outcome::Failed);
    if settle_pending_reviews(&c.job_id, &dag, &mut progress)? {
        c.progress(&progress).await?;
    }
    let publisher = evidence::Publisher::new(&graph, &pin, &c.job_id)?;
    if let Some(slots) = inventory(&graph)? {
        ensure!(
            plan.jobs
                .iter()
                .all(|j| compatible(Some(&slots), worker, j, true)),
            "incompatible worker"
        );
    }
    let mut active: Vec<Process> = Vec::new();
    loop {
        ensure!(!c.is_cancelled(), "cancelled");
        c.heartbeat().await?;
        for i in (0..active.len()).rev() {
            let process = &mut active[i];
            let record = &mut progress.history[process.index];
            let Some(reason) = process.poll(record)? else {
                continue;
            };
            let index = process.index;
            let data = std::mem::take(&mut process.capture.bytes);
            drop(active.swap_remove(i));
            let spec = plan
                .jobs
                .iter()
                .find(|j| j.id == record.attempt.id)
                .context("missing job")?;
            c.heartbeat().await?;
            registry_from_disk(&graph, &plan)?;
            publisher.publish(record, spec, reason, &data)?;
            if reason == "Succeeded" && record.steps.len() < spec.steps.len() {
                let next = &spec.steps[record.steps.len()];
                c.progress(&progress).await?;
                let record = &mut progress.history[index];
                let current = registry_from_disk(&graph, &plan)?;
                source::verify(&current.pin(&graph.repo, &graph.commit)?, None)?;
                active.push(start(&graph, c, index, record, next).await?);
                c.progress(&progress).await?;
                continue;
            }
            let mut reason = reason;
            if reason == "Succeeded" {
                let src_dir = record.dir.join("src");
                if publisher.publish_artifacts_from(record, spec, &src_dir).is_err() {
                    reason = "Failed";
                }
            }
            if reason == "Succeeded"
                && let Some(mode) = &spec.review
            {
                record.state = "AwaitingReview".into();
                record.review = Some(ReviewDecision {
                    mode: mode.clone(),
                    status: "pending".into(),
                    reviewer: None,
                    note: None,
                });
                progress.snapshot = dag
                    .pause_for_review(&progress.snapshot, &record.attempt)
                    .map_err(anyhow::Error::msg)?;
                c.progress(&progress).await?;
                continue;
            }
            record.state = reason.into();
            let outcome = if reason == "Succeeded" {
                Outcome::Succeeded
            } else {
                Outcome::Failed
            };
            progress.snapshot = dag
                .finish(&progress.snapshot, &record.attempt, outcome)
                .map_err(anyhow::Error::msg)?;
            // Settle before any other attempt can fail preparation or stall.
            c.progress(&progress).await?;
        }
        if settle_pending_reviews(&c.job_id, &dag, &mut progress)? {
            c.progress(&progress).await?;
        }
        let decision = dag
            .decide(&progress.snapshot, graph.limit)
            .map_err(anyhow::Error::msg)?;
        let outcome = decision.outcome();
        progress.snapshot = decision.next;
        progress.skipped = decision.skipped;
        let first = progress.history.len();
        for attempt in decision.ready {
            let dir = env::current_dir()?.join(format!(
                "{}-{}-{}-{}",
                c.job_id, c.attempt, attempt.id, attempt.number
            ));
            progress.history.push(Record {
                attempt,
                dir,
                worker: worker.into(),
                native_attempt: c.attempt,
                state: "Running".into(),
                steps: vec![],
                artifacts: vec![],
                review: None,
            });
        }
        if first < progress.history.len() || decision.complete {
            c.progress(&progress).await?;
        }
        if decision.complete {
            publisher.mark_complete();
            ensure!(outcome == Some(Outcome::Succeeded), "graph failed");
            return Ok(RunOutcome::Complete(serde_json::to_string(&progress)?));
        }
        for index in first..progress.history.len() {
            let attempt = progress.history[index].attempt.clone();
            let spec = plan
                .jobs
                .iter()
                .find(|j| j.id == attempt.id)
                .context("missing job")?;
            if spec.steps.is_empty()
                && let Some(mode) = &spec.review
            {
                let consumed_refs =
                    evidence::Publisher::collect_consumed_refs(&plan, &progress, spec)?;
                let record = &mut progress.history[index];
                record.artifacts = consumed_refs;
                record.state = "AwaitingReview".into();
                record.review = Some(ReviewDecision {
                    mode: mode.clone(),
                    status: "pending".into(),
                    reviewer: None,
                    note: None,
                });
                progress.snapshot = dag
                    .pause_for_review(&progress.snapshot, &attempt)
                    .map_err(anyhow::Error::msg)?;
                c.progress(&progress).await?;
                continue;
            }
            let dir = progress.history[index].dir.clone();
            let src = dir.join("src");
            fs::create_dir(&dir)?;
            fs::create_dir(&src)?;
            fs::create_dir(dir.join("tmp"))?;
            let current = registry_from_disk(&graph, &plan)?;
            let pinned = current.pin(&graph.repo, &graph.commit)?;
            source::verify(&pinned, Some(&src))?;
            publisher.stage_consumed(&plan, &progress, spec, &src)?;
            let record = &mut progress.history[index];
            active.push(start(&graph, c, index, record, &spec.steps[0]).await?);
            c.progress(&progress).await?;
        }
        if active.is_empty() && !decision.awaiting_review.is_empty() {
            if settle_pending_reviews(&c.job_id, &dag, &mut progress)? {
                c.progress(&progress).await?;
                continue;
            }
            c.progress(&progress).await?;
            return Ok(RunOutcome::AwaitingReview);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn registry_from_disk(graph: &Graph, plan: &planner::GraphPlan) -> Result<Registry> {
    let registry = registry()?;
    let pin = registry.pin(&graph.repo, &graph.commit)?;
    ensure!(
        pin.root() == graph.root && pin.workflow() == graph.workflow && pin.blob() == graph.blob,
        "pin drift"
    );
    ensure!(
        packages(&pin) == graph.inventory.is_some(),
        "approval mode changed"
    );
    inventory(graph)?;
    authorize(&pin, plan)?;
    Ok(registry)
}

struct Process {
    index: usize,
    child: Child,
    capture: capture::Capture,
    since: Instant,
}
impl Drop for Process {
    fn drop(&mut self) {
        // Kill the attempt process group, not just the tool itself.
        use rustix::process::{Pid, Signal, kill_process_group};
        if let Some(pid) = Pid::from_raw(self.child.id() as i32) {
            let _ = kill_process_group(pid, Signal::KILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Process {
    fn poll(&mut self, record: &mut Record) -> Result<Option<&'static str>> {
        let step = record.steps.last_mut().unwrap();
        let status = self.child.try_wait()?;
        step.elapsed_ms = self.since.elapsed().as_millis() as u64;
        if self.capture.overflow()? {
            return Ok(Some("LogLimit"));
        }
        if self.since.elapsed() >= Duration::from_secs(1200) {
            return Ok(Some("TimedOut"));
        }
        Ok(status.map(|s| {
            step.exit = s.code();
            if s.success() { "Succeeded" } else { "Failed" }
        }))
    }
}
async fn start(
    graph: &Graph,
    c: &JobContext,
    index: usize,
    record: &mut Record,
    step: &planner::PlannedStep,
) -> Result<Process> {
    c.heartbeat().await?;
    spawn_step(graph, index, record, step)
}

fn spawn_step(
    graph: &Graph,
    index: usize,
    record: &mut Record,
    step: &planner::PlannedStep,
) -> Result<Process> {
    let path = record.dir.join(format!("{}.log", step.id));
    let (capture, log) = capture::Capture::open(&path)?;
    let mut cmd = if let Some(slots) = inventory(graph)? {
        let tool = slots
            .get(&record.worker)
            .and_then(|slot| slot.executable(&step.argv[0]))
            .context("worker or tool not approved")?;
        let mut cmd = Command::new(tool);
        let path = env::join_paths([
            tool.parent().context("tool directory")?,
            std::path::Path::new("/usr/bin"),
            std::path::Path::new("/bin"),
        ])?;
        cmd.env_clear().env("HOME", &record.dir).env("PATH", path);
        cmd
    } else {
        let mut cmd = Command::new(&step.argv[0]);
        cmd.env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_BUILD_JOBS", "5")
            .env("CARGO_PROFILE_DEV_DEBUG", "0")
            .env("CARGO_TARGET_DIR", record.dir.join("target"));
        cmd
    };
    let child = cmd
        .args(&step.argv[1..])
        .current_dir(record.dir.join("src"))
        .env("TMPDIR", record.dir.join("tmp"))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0)
        .spawn()?;
    let process = Process {
        index,
        child,
        capture,
        since: Instant::now(),
    };
    fs::write(record.dir.join("pid"), process.child.id().to_string())?;
    record.steps.push(Step {
        check: step.id.clone(),
        log: path,
        exit: None,
        elapsed_ms: 0,
        log_ref: None,
        result_ref: None,
        cache: None,
    });
    Ok(process)
}

#[cfg(test)]
#[tokio::test]
#[ignore = "subprocess worker for linux/graph-verify --local"]
async fn fixture_worker() -> Result<()> {
    let rt = crate::store::open().await?;
    let worker = env::var("GRAPH_TEST_WORKER")?;
    rt.register_consumer(Runner(worker.clone()))?;
    rt.process_once("graphs", &worker).await?;
    Ok(())
}
