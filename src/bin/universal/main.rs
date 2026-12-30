use anyhow::{Result, bail, ensure};
use rust_ci_engine::{
    dag::{Outcome, Snapshot},
    universal::*,
};
use std::{env, fs, path::Path, process::Command};
fn main() -> Result<()> {
    let args = env::args().collect::<Vec<_>>();
    match &args[1..] {
        [mode, src, dir] if mode == "plan" => println!(
            "{}",
            serde_json::to_string(&plan(src.as_ref(), dir.as_ref())?)?
        ),
        [mode, src, file, policy, out] if mode == "run" => run(src, file, policy, Path::new(out))?,
        _ => bail!("plan SOURCE CATALOG_DIR | run SOURCE PLAN POLICY NEW_RUN_DIR"),
    }
    Ok(())
}
fn run(src: &str, file: &str, policy: &str, out: &Path) -> Result<()> {
    let admission = Admission::read(file.as_ref(), policy.as_ref(), src.as_ref())?;
    ensure!(
        admission.plan().reviews.is_empty(),
        "review gates require the native graph runner (graph-work / graph-local)"
    );
    ensure!(
        admission.plan().produces.is_empty() && admission.plan().consumes.is_empty(),
        "declared produces/consumes artifacts require the native graph runner (graph-work / graph-local)"
    );
    let graph = admission.schedule()?;
    let worker = env::current_exe()?.with_file_name("samsara-worker");
    fs::create_dir(out)?;
    let mut state = Snapshot::default();
    loop {
        let mut slot = None;
        let d = graph
            .decide_matching(&state, 1, |id| {
                slot = admission.compatible(id).next();
                slot.is_some()
            })
            .map_err(anyhow::Error::msg)?;
        let Some(attempt) = d.ready.first() else {
            println!("{}", serde_json::to_string(&state)?);
            match d.outcome() {
                Some(Outcome::Succeeded) => return Ok(()),
                None => {
                    eprintln!("WaitingForCompatibleWorker");
                    std::process::exit(3)
                }
                _ => bail!("failed"),
            }
        };
        let slot = slot.unwrap();
        let dir = out.join(format!(
            "attempt-{}-{}",
            digest(attempt.id.as_bytes()),
            attempt.number
        ));
        eprintln!("{} #{} -> {}", attempt.id, attempt.number, slot);
        let status = Command::new(&worker)
            .env_clear()
            .env("PATH", "/dev/null")
            .args([
                file,
                policy,
                admission.policy_digest(),
                src,
                &attempt.id,
                slot,
            ])
            .arg(dir)
            .status()?;
        ensure!(
            matches!(status.code(), Some(0 | 2)),
            "worker rejected or lost"
        );
        state = graph
            .finish(
                &d.next,
                attempt,
                if status.success() {
                    Outcome::Succeeded
                } else {
                    Outcome::Failed
                },
            )
            .map_err(anyhow::Error::msg)?;
    }
}
