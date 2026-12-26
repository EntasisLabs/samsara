//! Fixed, operator-owned Linux profile. No submitted shell or repository paths.
#[path = "native/graph.rs"]
mod graph;
#[path = "native/planner.rs"]
mod planner;
#[path = "native/source.rs"]
mod source;
#[path = "native/store.rs"]
mod store;
use anyhow::{Result as Fallible, ensure};
use ci::TerminalState::*;
use rust_ci_engine::{
    admission::{AdmissionPolicy, admit},
    contract as ci,
    validation::validate_result,
};
use serde::{Deserialize, Serialize};

use sha2::{Digest, Sha256};
use stasis::prelude::*;
use std::{
    env, fs,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
const REV: &str = "66a3027a76e1efa0ab4ab198844a4f42d5913d45";
const ENGINE_REV: &str = "737abea9f29c6712724f390d2e98db7da98a5abd";
const PLAN: &str = include_str!("../../linux/ci.gr");
const NATIVE: &str = include_str!("../../linux/native.txt");
#[derive(Clone, Debug, Serialize, Deserialize, StasisJob)]
#[stasis_job(name="ci.native",version=1,output=String,queue="ci")]
struct Build {
    profile: String,
    revision: String,
    #[serde(default)]
    plan: Option<planner::Plan>,
}
struct Worker(String);
fn request(b: &Build, id: &str) -> Fallible<ci::RunRequest> {
    let (repo, rev) = if b.profile == "engine" {
        ("engine", ENGINE_REV)
    } else {
        ("stasis", REV)
    };
    ensure!(b.revision == rev, "untrusted source");
    let (commands, source) = if let Some(plan) = &b.plan {
        let approved = match b.profile.as_str() {
            "engine" => planner::WORKSPACE,
            "stasis" if plan.source.ends_with(planner::LONG) => planner::LONG,
            "stasis" => planner::SHORT,
            _ => anyhow::bail!("unexpected plan"),
        };
        ensure!(planner::compile(repo, approved)? == *plan, "plan drift");
        (plan.commands.join("\n"), plan.source.as_str())
    } else {
        let probe = match b.profile.as_str() {
            "probe" => "sleep 60",
            "fail" => "false",
            "timeout" => "sleep 10",
            "pass" => "true",
            _ => anyhow::bail!("missing plan or unknown profile"),
        };
        (probe.to_owned(), PLAN)
    };
    let limits = ci::Limits {
        timeout_ms: if b.profile == "timeout" {
            1000
        } else {
            1200000
        },
        memory_bytes: 9 << 30,
        cpu_millis: 6000,
        max_processes: 512,
        max_log_bytes: 16 << 20,
    };
    let steps = commands
        .lines()
        .enumerate()
        .map(|(i, l)| ci::Step {
            id: format!("step-{i}"),
            capability: "ci.command.v1".into(),
            argv: l.split_whitespace().map(String::from).collect(),
            limits: limits.clone(),
        })
        .collect();
    let workflow = ci::Workflow {
        id: b.profile.clone(),
        grapheme_source: source.into(),
        entrypoint: "ci".into(),
        jobs: vec![ci::Job {
            id: "native".into(),
            needs: vec![],
            steps,
        }],
    };
    let tool = Command::new("rustc").arg("-V").output()?;
    ensure!(tool.status.success());
    Ok(ci::RunRequest {
        version: 1,
        run_id: id.into(),
        source: ci::Source {
            repository: repo.into(),
            revision: rev.into(),
        },
        environment: ci::Environment {
            os: "linux".into(),
            arch: env::consts::ARCH.into(),
            toolchain: String::from_utf8(tool.stdout)?.trim().into(),
            image_revision: fs::read_to_string("/proc/sys/kernel/osrelease")?
                .trim()
                .into(),
        },
        workflow,
    })
}
fn verify_unit(worker: &str) -> Fallible<()> {
    let group = fs::read_to_string("/proc/self/cgroup")?;
    let path = group
        .trim()
        .strip_prefix("0::/")
        .ok_or_else(|| anyhow::anyhow!("requires cgroup v2"))?;
    ensure!(
        path.ends_with(&format!("/rust-ci-{worker}.service")),
        "run via ./ci work NAME"
    );
    let read = |name: &str| fs::read_to_string(Path::new("/sys/fs/cgroup").join(path).join(name));
    ensure!(
        read("memory.max")?.trim().parse::<u64>()? <= 9 << 30
            && read("pids.max")?.trim().parse::<u32>()? <= 512
    );
    let cpu = read("cpu.max")?;
    let mut fields = cpu.split_whitespace();
    ensure!(
        fields.next().unwrap_or("").parse::<u64>()?
            <= 6 * fields.next().unwrap_or("").parse::<u64>()?
    );
    Ok(())
}
fn prepare(dir: &Path, r: &ci::RunRequest, plan: Option<&planner::Plan>) -> Fallible<()> {
    fs::write(dir.join("request.json"), serde_json::to_vec_pretty(r)?)?;
    fs::write(dir.join("ci.gr"), &r.workflow.grapheme_source)?;
    if let Some(plan) = plan {
        fs::write(dir.join("plan.json"), serde_json::to_vec_pretty(&plan.ir)?)?;
        let repo = if r.workflow.id == "engine" {
            Path::new(env!("CARGO_MANIFEST_DIR")).to_owned()
        } else {
            Path::new(&env::var("HOME")?).join("entasis-labs/stasis")
        };
        let archive = dir.join("source.tar");
        ensure!(
            Command::new("git")
                .current_dir(repo)
                .args(["archive", &r.source.revision])
                .stdout(fs::File::create(&archive)?)
                .status()?
                .success()
        );
        ensure!(
            Command::new("tar")
                .arg("xf")
                .arg(&archive)
                .arg("-C")
                .arg(dir.join("src"))
                .status()?
                .success()
        );
        if r.workflow.id == "engine" {
            return Ok(());
        }
        ensure!(
            plan.commands.iter().map(String::as_str).eq(NATIVE.lines()),
            "stasis parity failed"
        );
        let yaml = fs::read_to_string(dir.join("src/.github/workflows/native.yml"))?;
        ensure!(
            yaml.split("  dst-nightly:")
                .next()
                .unwrap_or_default()
                .lines()
                .filter_map(|s| s.trim().strip_prefix("run: "))
                .eq(NATIVE.lines()),
            "native workflow drift"
        );
    }
    Ok(())
}
async fn run(worker: &str, b: Build, c: &JobContext) -> Fallible<String> {
    verify_unit(worker)?;
    let spec = request(&b, &c.job_id)?;
    let policy = AdmissionPolicy {
        execution_enabled: true,
        isolation_verified: true,
        trusted_repositories: vec!["stasis".into(), "engine".into()],
        trusted_workflows: vec![spec.workflow.clone()],
        supported_environment: Some(spec.environment.clone()),
        capabilities: vec!["ci.command.v1".into()],
        ceiling: Some(spec.workflow.jobs[0].steps[0].limits.clone()),
    };
    let admitted = admit(spec, &policy).map_err(anyhow::Error::msg)?;
    let r = admitted.request();
    let dir = env::current_dir()?.join(format!("{}-{}", c.job_id, c.attempt));
    fs::create_dir(&dir)?;
    fs::create_dir(dir.join("src"))?;
    let attempt = ci::AttemptIdentity {
        worker_id: worker.into(),
        native_job_id: c.job_id.clone(),
        native_attempt: c.attempt,
    };
    fs::write(dir.join("started.json"), serde_json::to_vec(&attempt)?)?;
    prepare(&dir, r, b.plan.as_ref())?;
    let mut results = vec![];
    let mut state = Success;
    for s in &r.workflow.jobs[0].steps {
        let mut res = ci::StepResult {
            step_id: s.id.clone(),
            state: Skipped,
            exit_code: None,
            logs: vec![],
        };
        if state == Success {
            c.heartbeat().await?;
            let path = dir.join(format!("{}.log", s.id));
            let log = fs::File::create_new(&path)?;
            let mut child = Command::new(&s.argv[0])
                .args(&s.argv[1..])
                .current_dir(dir.join("src"))
                .env("CARGO_NET_OFFLINE", "true")
                .env("CARGO_BUILD_JOBS", "5")
                .env("CARGO_PROFILE_DEV_DEBUG", "0")
                .env("CARGO_TARGET_DIR", env::current_dir()?.join("cache"))
                .stdin(Stdio::null())
                .stdout(log.try_clone()?)
                .stderr(log)
                .spawn()?;
            fs::write(dir.join("pid"), child.id().to_string())?;
            let start = Instant::now();
            loop {
                if let Some(status) = child.try_wait()? {
                    res.exit_code = status.code();
                    state = if status.success() { Success } else { Failure };
                    break;
                }
                if start.elapsed() >= Duration::from_millis(s.limits.timeout_ms)
                    || path.metadata()?.len() > s.limits.max_log_bytes
                {
                    state = if start.elapsed() >= Duration::from_millis(s.limits.timeout_ms) {
                        TimedOut
                    } else {
                        Failure
                    };
                    let _ = child.kill();
                    child.wait()?;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
                if c.is_cancelled() || c.heartbeat().await.is_err() {
                    let _ = child.kill();
                    child.wait()?;
                    state = Cancelled;
                    break;
                }
            }
            let len = path.metadata()?.len();
            let truncated = len > s.limits.max_log_bytes;
            if truncated {
                fs::OpenOptions::new()
                    .write(true)
                    .open(&path)?
                    .set_len(s.limits.max_log_bytes)?;
                state = Failure;
                res.exit_code = None;
            }
            let bytes = fs::read(&path)?;
            res.state = state;
            res.logs.push(ci::LogReference {
                uri: format!("file://{}", path.display()),
                sha256: format!("{:x}", Sha256::digest(&bytes)),
                bytes: bytes.len() as u64,
                truncated,
            });
        }
        results.push(res);
    }
    let result = ci::RunResult {
        version: 1,
        run_id: r.run_id.clone(),
        source: r.source.clone(),
        workflow: r.workflow.clone(),
        state,
        jobs: vec![ci::JobResult {
            job_id: "native".into(),
            state,
            attempt: Some(attempt),
            environment: r.environment.clone(),
            steps: results,
            artifacts: vec![],
        }],
    };
    validate_result(&result, r).map_err(anyhow::Error::msg)?;
    let text = serde_json::to_string(&result)?;
    fs::write(dir.join("result.json"), &text)?;
    ensure!(state == Success, "{state:?}: {}", dir.display());
    c.heartbeat().await?;
    Ok(text)
}
#[async_trait]
impl JobConsumer<Build> for Worker {
    async fn consume(&self, b: Build, c: JobContext) -> JobResult<String> {
        run(&self.0, b, &c)
            .await
            .map_err(|e| JobConsumeError::Fatal(e.to_string()))
    }
}
#[tokio::main]
async fn main() -> Fallible<()> {
    let a: Vec<_> = env::args().collect();
    if let [_, op, name] = a.as_slice()
        && matches!(op.as_str(), "fleet-agent" | "local-agent")
    {
        return graph::fleet::agent(name, op == "local-agent");
    }
    // Compile local edits for review. Never enqueue arbitrary source.
    if let [_, op, repo, path] = a.as_slice()
        && op == "plan"
    {
        let plan = planner::compile(repo, &fs::read_to_string(path)?)?;
        println!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    let rt = crate::store::open().await?;
    if a.get(1).is_some_and(|op| op.starts_with("graph-")) {
        return graph::cli(&rt, &a[1..]).await;
    }
    ensure!(
        a.len() == 3,
        "plan REPO FILE | submit PROFILE | work NAME | inspect ID | result ID | cancel ID"
    );
    let arg = &a[2];
    rt.register_consumer(Worker(arg.clone()))?;
    match a[1].as_str() {
        "submit" => {
            let (profile, rev, plan) = match arg.as_str() {
                "stasis" => (
                    "stasis",
                    REV,
                    Some(planner::compile("stasis", planner::LONG)?),
                ),
                "rustci" => (
                    "stasis",
                    REV,
                    Some(planner::compile("stasis", planner::SHORT)?),
                ),
                "engine" => (
                    "engine",
                    ENGINE_REV,
                    Some(planner::compile("engine", planner::WORKSPACE)?),
                ),
                other => (other, REV, None),
            };
            let b = Build {
                profile: profile.into(),
                revision: rev.into(),
                plan,
            };
            request(&b, "check")?;
            println!("{}", rt.enqueue_job(b).submit().await?.id());
        }
        "work" => {
            verify_unit(arg)?;
            println!("{:?}", rt.process_once("ci", arg).await?);
        }
        "result" => {
            let h = rt.attach_job::<Build>(arg).await?;
            match h.result().await? {
                JobOutcome::Succeeded(raw) => println!("{raw}"),
                other => anyhow::bail!("not successful: {other:?}"),
            }
        }
        "inspect" | "cancel" => {
            let h = rt.attach_job::<Build>(arg).await?;
            if a[1] == "cancel" {
                println!("cancel: {}", h.cancel().await?);
            }
            let started = fs::read_dir(".")?
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .strip_prefix(&format!("{arg}-"))
                        .is_some_and(|n| n.parse::<u32>().is_ok())
                        && e.path().join("started.json").is_file()
                })
                .count();
            println!(
                "{:?} started={started} settled_attempts={} {:?}",
                h.status().await?,
                h.attempts().await?.len(),
                h.result().await?
            );
        }
        _ => anyhow::bail!("bad operation"),
    }
    Ok(())
}

#[test]
fn rejects_plan_drift() -> Fallible<()> {
    let mut plan = planner::compile("stasis", planner::SHORT)?;
    plan.commands[0] = "false".into();
    let job = Build {
        profile: "stasis".into(),
        revision: REV.into(),
        plan: Some(plan),
    };
    ensure!(request(&job, "test").is_err());
    Ok(())
}
