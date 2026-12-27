//! Coordinator client. Keep native's diagnostics and process environment out of errors.
use rust_ci_engine::validation::full_revision;
use serde_json::{Value, json};
use std::{
    env,
    io::Read,
    path::PathBuf,
    process::{Command, ExitCode, Stdio},
    thread,
    time::{Duration, Instant},
};

const HELP: &str = "Samsara — run approved CI graphs on the coordinator

Usage: samsara [--json] COMMAND
  submit REPO OID LIMIT    Queue a registered alias, full lowercase commit, limit 1–4
  status RUN               Show current state and attempt history
  wait RUN SECONDS         Wait up to 1–3600 seconds for a terminal state
  cancel RUN               Request cancellation; check status afterwards

Set CI_STATE to an existing absolute coordinator state directory.
Only Succeeded means green; a successful query can report a failed run.";

// Only static, allowlisted messages cross the CLI error boundary.
type Error = (&'static str, &'static str);
type Result<T> = std::result::Result<T, Error>;
const USAGE: Error = (
    "invalid_arguments",
    "Invalid arguments. See samsara --help.",
);
const STATE: Error = (
    "invalid_state",
    "Set CI_STATE to an existing absolute directory.",
);
const START: Error = (
    "native_unavailable",
    "Check the sibling native executable and state permissions.",
);
const RESPONSE: Error = (
    "invalid_response",
    "Unexpected native response. Verify installed versions and reconcile before retrying.",
);
const TIMEOUT: Error = (
    "timeout",
    "Wait expired. Check status; the run was not canceled.",
);

fn valid_run(id: &str) -> bool {
    id.strip_prefix("job-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn native(op: &str, args: &[&str], deadline: Option<Instant>) -> Result<Vec<u8>> {
    let state = PathBuf::from(env::var_os("CI_STATE").ok_or(STATE)?);
    if !state.is_absolute() || !state.is_dir() {
        return Err(STATE);
    }
    let bin = env::current_exe()
        .map_err(|_| START)?
        .with_file_name(format!("native{}", env::consts::EXE_SUFFIX));
    let mut cmd = Command::new(bin);
    cmd.arg(op)
        .args(args)
        .current_dir(state)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    let (status, bytes) = if let Some(end) = deadline {
        // Drain concurrently so a large graph cannot fill the pipe and stall wait.
        let mut child = cmd.spawn().map_err(|_| START)?;
        let mut pipe = child.stdout.take().ok_or(RESPONSE)?;
        let reader = thread::spawn(move || {
            let mut buf = Vec::new();
            pipe.read_to_end(&mut buf).map(|_| buf)
        });
        loop {
            if Instant::now() >= end {
                let _ = child.kill();
                let _ = child.wait();
                return Err(TIMEOUT);
            }
            if reader.is_finished()
                && let Some(status) = child.try_wait().map_err(|_| RESPONSE)?
            {
                break (
                    status,
                    reader.join().map_err(|_| RESPONSE)?.map_err(|_| RESPONSE)?,
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    } else {
        let out = cmd.output().map_err(|_| START)?;
        (out.status, out.stdout)
    };
    if !status.success() {
        return Err((
            "native_error",
            match op {
                "graph-submit" => {
                    "Submission failed. Check approval and store; reconcile before resubmitting."
                }
                "graph-cancel" => "Cancellation failed. Check run ID, store and current status.",
                _ => "Status unavailable. Check run ID and store configuration.",
            },
        ));
    }
    Ok(bytes)
}

fn snapshot(op: &str, run: &str, deadline: Option<Instant>) -> Result<Value> {
    let data: Value =
        serde_json::from_slice(&native(op, &[run], deadline)?).map_err(|_| RESPONSE)?;
    if data["id"] != run
        || !data["state"].is_string()
        || !data["submission"].is_object()
        || !data["progress"]["history"].is_array()
    {
        return Err(RESPONSE);
    }
    Ok(data)
}

fn execute(args: &[&str]) -> Result<Value> {
    match args {
        ["help" | "--help" | "-h"] => Ok(json!({"help": HELP})),
        ["submit", repo, oid, limit] => {
            if repo.is_empty()
                || repo.len() > 128
                || repo.starts_with('-')
                || matches!(*repo, "." | "..")
                || repo.eq_ignore_ascii_case(".git")
                || !repo
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                return Err(("invalid_repo", "Expected a registered repository alias."));
            }
            if !full_revision(oid) {
                return Err(("invalid_oid", "Expected a full lowercase Git commit ID."));
            }
            if !matches!(*limit, "1" | "2" | "3" | "4") {
                return Err(("invalid_limit", "Concurrency must be 1–4."));
            }
            let bytes = native("graph-submit", &args[1..], None)?;
            let id = std::str::from_utf8(&bytes).map_err(|_| RESPONSE)?.trim();
            if !valid_run(id) {
                return Err(RESPONSE);
            }
            Ok(json!({"run_id": id}))
        }
        ["status" | "cancel", id] | ["wait", id, _] if !valid_run(id) => {
            Err(("invalid_run", "Expected a run ID like job-1."))
        }
        ["status", id] => snapshot("graph-status", id, None),
        ["cancel", id] => {
            snapshot("graph-cancel", id, None)?;
            Ok(json!({"run_id": id}))
        }
        ["wait", id, seconds] => {
            let seconds = seconds
                .parse::<u64>()
                .ok()
                .filter(|n| (1..=3600).contains(n))
                .ok_or(USAGE)?;
            let end = Instant::now() + Duration::from_secs(seconds);
            loop {
                let data = snapshot("graph-status", id, Some(end))?;
                if matches!(
                    data["state"].as_str(),
                    Some("Succeeded" | "Canceled" | "Failed" | "DeadLetter")
                ) {
                    return Ok(data);
                }
                thread::sleep(
                    Duration::from_secs(5).min(end.saturating_duration_since(Instant::now())),
                );
                if Instant::now() >= end {
                    return Err(TIMEOUT);
                }
            }
        }
        _ => Err(USAGE),
    }
}

fn human(data: &Value) {
    if let Some(help) = data["help"].as_str() {
        println!("{help}");
    } else if let Some(id) = data["run_id"].as_str() {
        println!("{id}");
    } else {
        let sub = &data["submission"];
        println!(
            "{} {}  {} @ {}",
            data["id"], data["state"], sub["repo"], sub["commit"]
        );
        for item in data["progress"]["history"].as_array().into_iter().flatten() {
            println!(
                "  {} attempt {}: {} on {}",
                item["attempt"]["id"], item["attempt"]["number"], item["state"], item["worker"]
            );
            for step in item["steps"].as_array().into_iter().flatten() {
                println!("    {} exit {}", step["check"], step["exit"]);
            }
        }
    }
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).peekable();
    let json_mode = args.next_if(|a| a == "--json").is_some();
    let args: Vec<_> = args.collect();
    let result = args
        .iter()
        .map(|a| a.to_str().ok_or(USAGE))
        .collect::<Result<Vec<_>>>()
        .and_then(|args| execute(&args));
    match result {
        Ok(data) => {
            if json_mode {
                println!("{}", json!({"version":1,"ok":true,"data":data}));
            } else {
                human(&data);
            }
            ExitCode::SUCCESS
        }
        Err((code, message)) => {
            if json_mode {
                println!(
                    "{}",
                    json!({"version":1,"ok":false,"error":{"code":code,"message":message}})
                );
            } else {
                eprintln!("samsara: {message}");
            }
            ExitCode::FAILURE
        }
    }
}
