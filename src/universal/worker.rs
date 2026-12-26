use super::*;
use rustix::process::{Pid, Signal, kill_process_group};
use std::{
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub fn execute(
    admission: &Admission,
    id: &str,
    worker: &str,
    source: &Path,
    scratch: &Path,
) -> Result<bool> {
    ensure!(
        admission.plan.steps.contains_key(id) && admission.compatible(id).any(|w| w == worker),
        "incompatible worker"
    );
    fs::create_dir(scratch)?;
    let home = scratch.canonicalize()?;
    ensure!(
        !home.starts_with(source.canonicalize()?),
        "scratch under source"
    );
    let cwd = home.join("src");
    ensure!(
        snapshot(source, Some(&cwd))?.0 == admission.plan.source,
        "source changed"
    );
    for step in &admission.plan.steps[id] {
        let tool = &admission.policy.workers[worker].tools[&step.tool];
        ensure!(
            digest(&fs::read(&tool.path)?) == tool.sha256,
            "changed tool"
        );
        eprintln!(
            "{worker} {} {} {:?}",
            admission.policy.plan_sha256, tool.sha256, step.argv
        );
        let mut child = Command::new(&tool.path)
            .args(&step.argv[1..])
            .current_dir(&cwd)
            .env_clear()
            .env("PATH", "/dev/null")
            .env("HOME", &home)
            .env("TMPDIR", &home)
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()?;
        let pid = Pid::from_raw(child.id() as i32).context("invalid pid")?;
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Ok(false);
                }
                break;
            }
            if start.elapsed() > Duration::from_secs(120) {
                let _ = kill_process_group(pid, Signal::KILL);
                let _ = child.kill();
                child.wait()?;
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    Ok(true)
}
