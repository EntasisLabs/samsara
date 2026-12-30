//! One private duplex pipe per DAG attempt. The coordinator alone holds a Stasis
//! grant. No worker path, command, environment or database crosses the wire.
use super::*;
use anyhow::bail;
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    os::fd::{AsFd, OwnedFd},
    process::ChildStdin,
};

const FRAME: usize = 8192;
// JSON byte arrays require at most four wire bytes per captured byte.
const MAX_CAPTURE: usize = capture::LOG_PREFIX + 1;
const REPLY_LIMIT: usize = FRAME + 4 * MAX_CAPTURE;
const LEASE: Duration = Duration::from_secs(6);
const SETUP: Duration = Duration::from_secs(45);
const TICK: Duration = Duration::from_millis(100);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    version: u8,
    node: String,
    repo: String,
    commit: String,
    limit: usize,
    job: String,
    number: u32,
    plan: String,
    fence: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Permit {
    fence: String,
    seq: u32,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    fence: String,
    seq: u32,
    event: Event,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
enum Event {
    Ready,
    Running,
    Finished {
        check: String,
        exit: Option<i32>,
        elapsed_ms: u64,
        result: ResultCode,
        data: Vec<u8>,
        fingerprint: Option<String>,
    },
}
#[derive(Serialize, Deserialize)]
enum ResultCode {
    Succeeded,
    Failed,
    TimedOut,
    LogLimit,
}
impl ResultCode {
    fn name(&self) -> &'static str {
        match self {
            Self::Succeeded => "Succeeded",
            Self::Failed => "Failed",
            Self::TimedOut => "TimedOut",
            Self::LogLimit => "LogLimit",
        }
    }
}
fn digest(value: impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&value)?)))
}
fn identity(g: &Graph) -> Result<String> {
    let base = digest((
        &g.repo,
        &g.commit,
        &g.workflow,
        &g.blob,
        g.limit,
        &g.conditions,
        &g.plan,
    ))?;
    match &g.inventory {
        Some(hash) => digest((base, hash)),
        None => Ok(base),
    }
}
fn valid(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn nonblock(fd: impl AsFd) -> Result<()> {
    fcntl_setfl(&fd, fcntl_getfl(&fd)? | OFlags::NONBLOCK)?;
    Ok(())
}
fn send(out: &mut impl Write, msg: &impl Serialize) -> Result<()> {
    let mut data = serde_json::to_vec(msg)?;
    data.push(b'\n');
    ensure!(data.len() <= REPLY_LIMIT, "oversize message");
    let start = Instant::now();
    let mut pending = data.as_slice();
    while !pending.is_empty() {
        ensure!(start.elapsed() < LEASE, "write expired");
        match out.write(pending) {
            Ok(0) => bail!("closed pipe"),
            Ok(n) => pending = &pending[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1))
            }
            Err(e) => return Err(e.into()),
        }
    }
    out.flush()?;
    Ok(())
}
// Strict stop-and-wait: more than one outstanding message is a protocol error.
#[derive(Default)]
struct Frame(Vec<u8>);
impl Frame {
    fn poll<T: serde::de::DeserializeOwned>(&mut self, input: &mut impl Read) -> Result<Option<T>> {
        self.read(input, FRAME)
    }
    fn read<T: serde::de::DeserializeOwned>(
        &mut self,
        input: &mut impl Read,
        limit: usize,
    ) -> Result<Option<T>> {
        let mut buf = [0; FRAME];
        loop {
            match input.read(&mut buf) {
                Ok(0) => bail!("session closed"),
                Ok(n) => {
                    ensure!(self.0.len() + n <= limit, "oversize frame");
                    self.0.extend_from_slice(&buf[..n]);
                    if buf[..n].contains(&b'\n') {
                        break;
                    }
                    if self.0.len() == limit {
                        return Ok(None);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(e.into()),
            }
        }
        ensure!(
            self.0.last() == Some(&b'\n') && !self.0[..self.0.len() - 1].contains(&b'\n'),
            "pipelined frame"
        );
        Ok(Some(serde_json::from_slice(&std::mem::take(&mut self.0))?))
    }
}
fn receive<T: serde::de::DeserializeOwned>(input: &mut impl Read) -> Result<T> {
    let since = Instant::now();
    let mut frame = Frame::default();
    loop {
        ensure!(since.elapsed() < LEASE, "permit expired");
        if let Some(m) = frame.poll(input)? {
            return Ok(m);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn agent(node: &str, local: bool) -> Result<()> {
    ensure!(valid(node));
    if !local {
        verify_unit(node)?;
    }
    serve(node, io::stdout(), local)
}
fn serve(node: &str, mut output: impl Write + AsFd, local: bool) -> Result<()> {
    let mut input = io::stdin();
    nonblock(&input)?;
    nonblock(&output)?;
    let req: Offer = receive(&mut input)?;
    ensure!(
        req.version == 1
            && req.node == node
            && req.fence.len() == 64
            && req.fence.bytes().all(|b| b.is_ascii_hexdigit())
    );
    let registry = registry()?;
    let pin = registry.pin(&req.repo, &req.commit)?;
    let (graph, plan, _) = compile(&pin, req.limit)?;
    ensure!(
        !local || graph.inventory.is_some(),
        "local transport requires package approval"
    );
    ensure!(identity(&graph)? == req.plan, "plan drift");
    let job = plan
        .jobs
        .iter()
        .find(|j| j.id == req.job)
        .context("unknown job")?;
    ensure!(
        compatible(inventory(&graph)?.as_ref(), node, job, true),
        "incompatible worker"
    );
    ensure!((1..=job.max_attempts).contains(&req.number));
    let dir = env::current_dir()?.join(format!("slot-{}", req.fence));
    fs::create_dir(&dir)?;
    fs::create_dir(dir.join("tmp"))?;
    fs::create_dir(dir.join("src"))?;
    source::verify(&pin, Some(&dir.join("src")))?;
    ensure!(
        local || (job.produces.is_empty() && job.consumes.is_empty()),
        "declared produces/consumes artifacts are not supported on remote SSH fleet agents"
    );
    if local && !job.consumes.is_empty() {
        let handoff = env::current_dir()?.join(format!("handoff-{}", req.fence));
        for rel_path in &job.consumes {
            let from = handoff.join(rel_path);
            let to = dir.join("src").join(rel_path);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&from, &to)?;
        }
    }
    let mut rec = Record {
        attempt: Attempt {
            id: req.job,
            number: req.number,
        },
        worker: node.into(),
        native_attempt: 0,
        dir,
        state: "Running".into(),
        steps: vec![],
        artifacts: vec![],
        review: None,
    };
    let fingerprint = evidence::fingerprint(&graph, &pin);
    let mut seq = 0;
    let mut event = Event::Ready;
    for step in &job.steps {
        // Verify local policy before asking for permission to start each step.
        let current = registry_from_disk(&graph, &plan)?;
        source::verify(&current.pin(&graph.repo, &graph.commit)?, None)?;
        let mut process: Option<Process> = None;
        loop {
            send(
                &mut output,
                &Reply {
                    fence: req.fence.clone(),
                    seq,
                    event,
                },
            )?;
            seq += 1;
            let permit: Permit = receive(&mut input)?;
            ensure!(
                permit.fence == req.fence && permit.seq == seq,
                "wrong permit"
            );
            if process.is_none() {
                process = Some(spawn_step(&graph, 0, &mut rec, step)?);
            }
            let Some(reason) = process.as_mut().unwrap().poll(&mut rec)? else {
                event = Event::Running;
                continue;
            };
            let data = std::mem::take(&mut process.as_mut().unwrap().capture.bytes);
            drop(process);
            let done = rec.steps.last().unwrap();
            let result = match reason {
                "Succeeded" => ResultCode::Succeeded,
                "Failed" => ResultCode::Failed,
                "TimedOut" => ResultCode::TimedOut,
                "LogLimit" => ResultCode::LogLimit,
                _ => bail!("unknown status"),
            };
            event = Event::Finished {
                check: step.id.clone(),
                exit: done.exit,
                elapsed_ms: done.elapsed_ms,
                result,
                data,
                fingerprint: fingerprint.clone(),
            };
            if reason != "Succeeded" {
                return send(
                    &mut output,
                    &Reply {
                        fence: req.fence,
                        seq,
                        event,
                    },
                );
            }
            break;
        }
    }
    send(
        &mut output,
        &Reply {
            fence: req.fence,
            seq,
            event,
        },
    )
}

// No submitted hostname or shell. Require pinned host keys and a forced-command
// key; the literal remote command also fails closed without a configured agent.
#[cfg(not(test))]
fn transport(node: &str) -> Result<Command> {
    let mut cmd = Command::new("/usr/bin/ssh");
    cmd.args([
        "-T",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oClearAllForwardings=yes",
        "-oForwardAgent=no",
        "-oForwardX11=no",
        "-oConnectTimeout=8",
        "-oControlPath=none",
        "-oServerAliveInterval=2",
        "-oServerAliveCountMax=3",
        "--",
        node,
        "rust-ci-fleet-v1",
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    Ok(cmd)
}
#[cfg(test)]
fn transport(node: &str) -> Result<Command> {
    let mut cmd = Command::new(env::current_exe()?);
    cmd.current_dir(node)
        .args(["--exact", "graph::fleet::fixture_agent", "--ignored"])
        .env("FLEET_NODE", node)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    Ok(cmd)
}
struct Session {
    child: Child,
    input: fs::File,
    output: Option<ChildStdin>,
    frame: Frame,
    fence: String,
    seq: u32,
    index: usize,
    last: Instant,
    since: Instant,
}
impl Drop for Session {
    fn drop(&mut self) {
        // EOF cancels the process group on the agent. Reap even a stuck transport.
        drop(self.output.take());
        for _ in 0..10 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Session {
    fn open(index: usize, req: Offer, local: bool) -> Result<Self> {
        let mut cmd = if local {
            let mut cmd = Command::new(env::current_exe()?);
            cmd.args(["local-agent", &req.node]).stdout(Stdio::piped());
            cmd
        } else {
            transport(&req.node)?
        };
        let mut child = cmd.stdin(Stdio::piped()).spawn()?;
        #[cfg(not(test))]
        let input = child.stdout.take().unwrap();
        #[cfg(test)]
        let input = child.stderr.take().unwrap();
        let output = child.stdin.take();
        let mut s = Self {
            child,
            input: OwnedFd::from(input).into(),
            output,
            frame: Frame::default(),
            fence: req.fence.clone(),
            seq: 0,
            index,
            last: Instant::now(),
            since: Instant::now(),
        };
        nonblock(&s.input)?;
        nonblock(s.output.as_ref().unwrap())?;
        send(s.output.as_mut().unwrap(), &req)?;
        Ok(s)
    }
    fn poll(&mut self) -> Result<Option<Event>> {
        let timeout = if self.seq == 0 { SETUP } else { LEASE };
        ensure!(
            self.last.elapsed() < timeout && self.since.elapsed() < Duration::from_secs(3600),
            "expired session"
        );
        let Some(reply) = self.frame.read::<Reply>(&mut self.input, REPLY_LIMIT)? else {
            return Ok(None);
        };
        reply.validate(&self.fence, self.seq)?;
        Ok(Some(reply.event))
    }
    fn renew(&mut self) -> Result<()> {
        self.seq += 1;
        self.last = Instant::now();
        send(
            self.output.as_mut().unwrap(),
            &Permit {
                fence: self.fence.clone(),
                seq: self.seq,
            },
        )
    }
}
impl Reply {
    fn validate(&self, fence: &str, seq: u32) -> Result<()> {
        ensure!(
            self.fence == fence
                && self.seq == seq
                && matches!(self.event, Event::Ready) == (seq == 0),
            "stale or out-of-order reply"
        );
        Ok(())
    }
}
struct Fleet(String, Vec<String>, bool);
pub(super) async fn coordinate(
    rt: &StasisRuntime,
    name: &str,
    hosts: &[String],
    local: bool,
) -> Result<()> {
    ensure!(
        valid(name)
            && (1..=4).contains(&hosts.len())
            && hosts.iter().all(|n| valid(n))
            && hosts.iter().collect::<BTreeSet<_>>().len() == hosts.len(),
        "graph-fleet NAME ALIAS [ALIAS ...] (1..4 distinct)"
    );
    #[cfg(not(test))]
    if !local {
        verify_unit(name)?;
    }
    rt.register_consumer(Fleet(name.into(), hosts.to_vec(), local))?;
    println!(
        "{}",
        json!({"processed":rt.process_once("graphs",name).await?})
    );
    Ok(())
}
#[async_trait]
impl JobConsumer<Graph> for Fleet {
    async fn consume(&self, g: Graph, c: JobContext) -> JobResult<String> {
        #[cfg(not(test))]
        if !self.2 {
            verify_unit(&self.0).map_err(|e| JobConsumeError::Fatal(e.to_string()))?;
        }
        match self.schedule(g, &c).await {
            Ok(RunOutcome::Complete(out)) => Ok(out),
            Ok(RunOutcome::AwaitingReview) => Err(JobConsumeError::Retry {
                after: Some(Duration::ZERO),
                message: "awaiting review".into(),
            }),
            Ok(RunOutcome::UnsupportedTransport) => Err(JobConsumeError::Retry {
                after: Some(Duration::from_secs(1)),
                message:
                    "declared produces/consumes artifacts require graph-work or graph-local".into(),
            }),
            Err(e) => Err(JobConsumeError::Fatal(format!("{e:#}"))),
        }
    }
}

fn settle(p: &mut Progress, dag: &dag::Plan, i: usize, reason: &str) -> Result<()> {
    let r = &mut p.history[i];
    let outcome = if reason == "Succeeded" {
        Outcome::Succeeded
    } else {
        Outcome::Failed
    };
    p.snapshot = dag
        .finish(&p.snapshot, &r.attempt, outcome)
        .map_err(anyhow::Error::msg)?;
    r.state = reason.into();
    Ok(())
}

fn finish_step(
    record: &mut Record,
    job: &planner::PlannedJob,
    event: Event,
    publisher: &evidence::Publisher,
) -> Result<Option<&'static str>> {
    let Event::Finished {
        check,
        exit,
        elapsed_ms,
        result,
        data,
        fingerprint,
    } = event
    else {
        return Ok(None);
    };
    ensure!(
        data.len() <= MAX_CAPTURE
            && job
                .steps
                .get(record.steps.len())
                .is_some_and(|s| s.id == check)
            && (result.name() == "Succeeded") == (exit == Some(0)),
        "invalid completion"
    );
    let log = record.dir.join(format!("{check}.log"));
    fs::File::create_new(&log)?.write_all(&data[..data.len().min(capture::LOG_PREFIX)])?;
    record.steps.push(Step {
        check,
        exit,
        elapsed_ms,
        log,
        log_ref: None,
        result_ref: None,
        cache: None,
    });
    publisher
        .for_worker(&record.worker, fingerprint.as_deref())?
        .publish(record, job, result.name(), &data)?;
    Ok(
        (result.name() != "Succeeded" || record.steps.len() == job.steps.len())
            .then_some(result.name()),
    )
}
impl Fleet {
    async fn schedule(&self, g: Graph, c: &JobContext) -> Result<RunOutcome> {
        c.heartbeat().await?;
        let reg = registry()?;
        let pin = reg.pin(&g.repo, &g.commit)?;
        let (fresh, plan, dag) = compile(&pin, g.limit)?;
        ensure!(fresh == g, "pinned plan drift");
        ensure!(
            !self.2 || g.inventory.is_some(),
            "local transport requires package approval"
        );
        if !self.2
            && plan
                .jobs
                .iter()
                .any(|j| !j.produces.is_empty() || !j.consumes.is_empty())
        {
            return Ok(RunOutcome::UnsupportedTransport);
        }
        let slots = inventory(&g)?;
        let mut eligible = std::collections::BTreeMap::new();
        for job in &plan.jobs {
            let names = self
                .1
                .iter()
                .filter(|n| compatible(slots.as_ref(), n, job, self.2))
                .collect::<BTreeSet<_>>();
            ensure!(!names.is_empty(), "no compatible worker for {}", job.id);
            eligible.insert(job.id.as_str(), names);
        }
        let publisher = evidence::Publisher::new(&g, &pin, &c.job_id)?;
        let hash = identity(&g)?;
        let rt = crate::store::open().await?;
        let job = rt
            .attach_job::<Graph>(&c.job_id)
            .await?
            .job()
            .await?
            .context("missing graph")?;
        let mut p = resume(job.progress_json.as_deref())?;
        let history_start = p.history.len();
        p.retire("Interrupted", Outcome::Failed);
        if settle_pending_reviews(&c.job_id, &dag, &mut p)? {
            c.progress(&p).await?;
        }
        let mut active = Vec::<Session>::new();
        let mut nodes = self.1.clone();
        nodes.rotate_left(p.history.len() % self.1.len());
        loop {
            ensure!(!c.is_cancelled(), "cancelled");
            c.heartbeat().await?;
            for k in (0..active.len()).rev() {
                let s = &mut active[k];
                let i = s.index;
                let reason = match s.poll() {
                    Ok(None) => continue,
                    Err(e) => {
                        eprintln!("{} lost: {e}", p.history[i].worker);
                        "Disconnected"
                    }
                    Ok(Some(event)) => {
                        let boundary = !matches!(event, Event::Running);
                        let r = &mut p.history[i];
                        let spec = plan
                            .jobs
                            .iter()
                            .find(|j| j.id == r.attempt.id)
                            .context("unknown job")?;
                        if boundary {
                            registry_from_disk(&g, &plan)?;
                        }
                        match finish_step(r, spec, event, &publisher)? {
                            Some(reason) => reason,
                            None => {
                                if boundary {
                                    c.progress(&p).await?;
                                }
                                c.heartbeat().await?;
                                if s.renew().is_ok() {
                                    continue;
                                }
                                "Disconnected"
                            }
                        }
                    }
                };
                let finished_fence = active[k].fence.clone();
                let spec = plan
                    .jobs
                    .iter()
                    .find(|j| j.id == p.history[i].attempt.id)
                    .context("unknown job")?;
                let mut reason = reason;
                let mut paused_review = false;
                if reason == "Succeeded" && self.2 && !spec.produces.is_empty() {
                    let slot_src = env::current_dir()?
                        .join(format!("slot-{finished_fence}"))
                        .join("src");
                    if publisher
                        .publish_artifacts_from(&mut p.history[i], spec, &slot_src)
                        .is_err()
                    {
                        reason = "Failed";
                    }
                }
                if reason == "Succeeded"
                    && let Some(mode) = &spec.review
                {
                    let r = &mut p.history[i];
                    r.state = "AwaitingReview".into();
                    r.review = Some(ReviewDecision {
                        mode: mode.clone(),
                        status: "pending".into(),
                        reviewer: None,
                        note: None,
                    });
                    p.snapshot = dag
                        .pause_for_review(&p.snapshot, &r.attempt)
                        .map_err(anyhow::Error::msg)?;
                    paused_review = true;
                }
                if !paused_review {
                    settle(&mut p, &dag, i, reason)?;
                }
                c.progress(&p).await?;
                drop(active.swap_remove(k));
            }
            if settle_pending_reviews(&c.job_id, &dag, &mut p)? {
                c.progress(&p).await?;
            }
            // Quarantine slots that disconnected during this coordinator attempt.
            nodes.retain(|n| {
                !p.history[history_start..].iter().any(|r| {
                    r.native_attempt == c.attempt && r.worker == *n && r.state == "Disconnected"
                })
            });
            let mut assignments = std::collections::VecDeque::new();
            let d = dag
                .decide_matching(&p.snapshot, g.limit.min(nodes.len()), |id| {
                    let Some(pos) = nodes.iter().position(|n| {
                        eligible[id].contains(n)
                            && !assignments.contains(n)
                            && !p
                                .history
                                .iter()
                                .any(|r| r.state == "Running" && r.worker == *n)
                    }) else {
                        return false;
                    };
                    let node = nodes.remove(pos);
                    nodes.push(node.clone());
                    assignments.push_back(node);
                    true
                })
                .map_err(anyhow::Error::msg)?;
            let outcome = d.outcome();
            p.snapshot = d.next;
            p.skipped = d.skipped;
            if d.complete {
                publisher.mark_complete();
                c.progress(&p).await?;
                ensure!(outcome == Some(Outcome::Succeeded), "graph failed");
                return Ok(RunOutcome::Complete(serde_json::to_string(&p)?));
            }
            if active.is_empty() && d.ready.is_empty() && !d.awaiting_review.is_empty() {
                if settle_pending_reviews(&c.job_id, &dag, &mut p)? {
                    c.progress(&p).await?;
                    continue;
                }
                c.progress(&p).await?;
                return Ok(RunOutcome::AwaitingReview);
            }
            ensure!(!nodes.is_empty(), "all fleet slots disconnected");
            ensure!(
                !active.is_empty() || !d.ready.is_empty(),
                "no compatible fleet slots remain"
            );
            let first = p.history.len();
            for attempt in d.ready {
                let node = assignments.pop_front().context("no reserved slot")?;
                let dir = env::current_dir()?.join(format!(
                    "{}-{}-{}-{}",
                    c.job_id, c.attempt, attempt.id, attempt.number
                ));
                p.history.push(Record {
                    attempt,
                    dir,
                    worker: node,
                    native_attempt: c.attempt,
                    state: "Running".into(),
                    steps: vec![],
                    artifacts: vec![],
                    review: None,
                });
            }
            if first < p.history.len() {
                c.progress(&p).await?;
            }
            for i in first..p.history.len() {
                let attempt = p.history[i].attempt.clone();
                let spec = plan
                    .jobs
                    .iter()
                    .find(|j| j.id == attempt.id)
                    .context("unknown job")?;
                if spec.steps.is_empty()
                    && let Some(mode) = &spec.review
                {
                    let consumed_refs =
                        evidence::Publisher::collect_consumed_refs(&plan, &p, spec)?;
                    let r = &mut p.history[i];
                    r.artifacts = consumed_refs;
                    r.state = "AwaitingReview".into();
                    r.review = Some(ReviewDecision {
                        mode: mode.clone(),
                        status: "pending".into(),
                        reviewer: None,
                        note: None,
                    });
                    p.snapshot = dag
                        .pause_for_review(&p.snapshot, &attempt)
                        .map_err(anyhow::Error::msg)?;
                    c.progress(&p).await?;
                    continue;
                }
                let r = &p.history[i];
                fs::create_dir(&r.dir)?;
                let fence = digest((&c.job_id, c.attempt, &self.0, &r.worker, &r.attempt, &hash))?;
                if self.2 && !spec.consumes.is_empty() {
                    let handoff = env::current_dir()?.join(format!("handoff-{fence}"));
                    fs::create_dir_all(&handoff)?;
                    publisher.stage_consumed(&plan, &p, spec, &handoff)?;
                }
                let req = Offer {
                    version: 1,
                    node: r.worker.clone(),
                    repo: g.repo.clone(),
                    commit: g.commit.clone(),
                    limit: g.limit,
                    job: r.attempt.id.clone(),
                    number: r.attempt.number,
                    plan: hash.clone(),
                    fence,
                };
                c.heartbeat().await?;
                match Session::open(i, req, self.2) {
                    Ok(s) => active.push(s),
                    Err(e) => {
                        eprintln!("launch failed: {e}");
                        settle(&mut p, &dag, i, "Disconnected")?;
                        c.progress(&p).await?;
                    }
                }
            }
            let wait = if active.iter().any(|s| !s.frame.0.is_empty()) {
                Duration::from_millis(1)
            } else {
                TICK
            };
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "private subprocess for linux/fleet-verify"]
fn fixture_agent() -> Result<()> {
    fs::write("agent.pid", std::process::id().to_string())?;
    serve(&env::var("FLEET_NODE")?, io::stderr(), false)
}
#[cfg(test)]
#[tokio::test]
#[ignore = "private subprocess for linux/fleet-verify"]
async fn fixture_coordinator() -> Result<()> {
    let rt = crate::store::open().await?;
    let hosts = env::var("FLEET_NODES")?
        .split(',')
        .map(String::from)
        .collect::<Vec<_>>();
    coordinate(&rt, "fixture", &hosts, false).await
}

#[cfg(test)]
#[test]
fn reject_stale_duplicate_and_unsolicited_completion() {
    let completion = Reply {
        fence: "old".into(),
        seq: 9,
        event: Event::Finished {
            check: "test".into(),
            exit: Some(0),
            elapsed_ms: 20,
            result: ResultCode::Succeeded,
            data: vec![],
            fingerprint: None,
        },
    };
    assert!(completion.validate("old", 9).is_ok());
    assert!(completion.validate("replacement", 9).is_err());
    assert!(completion.validate("old", 10).is_err());
    assert!(
        Reply {
            seq: 0,
            ..completion
        }
        .validate("old", 0)
        .is_err()
    );
}
#[cfg(test)]
#[test]
fn full_capture_round_trips_only_as_a_reply() -> Result<()> {
    let completion = Reply {
        fence: "a".repeat(64),
        seq: 1,
        event: Event::Finished {
            check: "test".into(),
            exit: Some(0),
            elapsed_ms: 20,
            result: ResultCode::Succeeded,
            data: vec![255; MAX_CAPTURE],
            fingerprint: Some("b".repeat(64)),
        },
    };
    let mut wire = Vec::new();
    send(&mut wire, &completion)?;
    assert!(wire.len() <= REPLY_LIMIT);
    let mut small = Frame::default();
    let mut input = wire.as_slice();
    assert!(small.poll::<Reply>(&mut input)?.is_none());
    assert!(small.poll::<Reply>(&mut input).is_err());
    let reply = Frame::default()
        .read::<Reply>(&mut wire.as_slice(), REPLY_LIMIT)?
        .unwrap();
    reply.validate(&completion.fence, completion.seq)?;
    let Event::Finished { data, .. } = reply.event else {
        panic!("expected completion");
    };
    assert_eq!(data, vec![255; MAX_CAPTURE]);
    Ok(())
}

#[cfg(test)]
#[test]
fn bounded_input_and_fixed_authority() {
    for alias in ["-oProxyCommand=x", "host;id", "x@y", "../a", ""] {
        assert!(!valid(alias));
    }
    let mut frame = Frame::default();
    assert!(
        frame
            .poll::<Permit>(&mut &vec![b'x'; FRAME][..])
            .unwrap()
            .is_none()
    );
    assert!(frame.poll::<Permit>(&mut &b"\n"[..]).is_err());
    assert!(
        Frame::default()
            .poll::<Permit>(&mut &b"{}\n{}\n"[..])
            .is_err()
    );
    let offer = json!({"version":1,"repo":"fixture","node":"a","job":"x","number":1,"commit":"a","plan":"hash","limit":1,"fence":"x","argv":["id"]});
    assert!(serde_json::from_value::<Offer>(offer).is_err());
}
