use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::PathBuf,
};

pub const MAX_FILES: usize = 8;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

// Input types deliberately cannot be serialized. Ignore all other export fields.
#[derive(Deserialize)]
struct Status {
    id: String,
    state: String,
    submission: Submission,
    progress: Progress,
}
#[derive(Deserialize)]
struct Submission {
    plan: Plan,
}
#[derive(Deserialize)]
struct Plan {
    jobs: Vec<Job>,
}
#[derive(Deserialize)]
struct Job {
    id: String,
    max_attempts: u32,
    needs: Vec<String>,
}
#[derive(Deserialize)]
struct Progress {
    history: Vec<Record>,
    skipped: Vec<String>,
}
#[derive(Deserialize)]
struct Record {
    attempt: Attempt,
    worker: String,
    state: String,
    steps: Vec<Step>,
}
#[derive(Deserialize)]
struct Attempt {
    id: String,
    number: u32,
}
#[derive(Deserialize)]
struct Step {
    check: String,
    exit: Option<i32>,
    elapsed_ms: u64,
}

#[derive(Serialize)]
pub struct Model {
    caption: String,
    cards: Vec<Card>,
}
#[derive(Serialize)]
struct Card {
    id: String,
    result: String,
    jobs: Vec<JobView>,
}
#[derive(Serialize)]
struct JobView {
    id: String,
    needs: Vec<String>,
    limit: u32,
    skipped: bool,
    attempts: Vec<AttemptView>,
}
#[derive(Serialize)]
struct AttemptView {
    number: u32,
    worker: String,
    state: String,
    steps: Vec<StepView>,
}
#[derive(Serialize)]
struct StepView {
    check: String,
    exit: Option<i32>,
    ms: u64,
}

fn label(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    (1..=64).contains(&s.len())
        && !s.starts_with(['.', '-'])
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        && ![
            "ghp_",
            "gho_",
            "ghu_",
            "ghs_",
            "ghr_",
            "github_pat_",
            "akia",
            "asia",
            "sk-",
            "xox",
            "glpat-",
            "eyj",
        ]
        .iter()
        .any(|p| lower.starts_with(p))
}

fn read(path: &PathBuf) -> Option<Status> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        // A writer may swap the last path component between stat and open.
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub fn load(paths: &[PathBuf]) -> Option<Model> {
    if !(1..=MAX_FILES).contains(&paths.len()) {
        return None;
    }
    project(paths.iter().map(read).collect::<Option<Vec<_>>>()?)
}

fn project(statuses: Vec<Status>) -> Option<Model> {
    let mut cards = Vec::new();
    let mut ids = HashSet::new();
    let (mut attempts, mut skips, mut steps) = (0, 0, 0);
    for status in statuses {
        if !label(&status.id)
            || !ids.insert(status.id.clone())
            || !matches!(
                status.state.as_str(),
                "Enqueued"
                    | "Leased"
                    | "Running"
                    | "Succeeded"
                    | "Failed"
                    | "DeadLetter"
                    | "Canceled"
            )
        {
            return None;
        }
        let jobs = status.submission.plan.jobs;
        let mut planned = HashMap::new();
        if !(1..=64).contains(&jobs.len())
            || !jobs.iter().all(|j| {
                label(&j.id)
                    && j.max_attempts > 0
                    && planned.insert(j.id.as_str(), j.max_attempts).is_none()
            })
        {
            return None;
        }
        // Resolve in waves; dangling edges and cycles cannot make progress.
        let mut resolved = HashSet::new();
        for job in &jobs {
            if job.needs.len() >= jobs.len()
                || job.needs.iter().collect::<HashSet<_>>().len() != job.needs.len()
            {
                return None;
            }
        }
        while resolved.len() < jobs.len() {
            let before = resolved.len();
            for job in &jobs {
                if job.needs.iter().all(|id| resolved.contains(id.as_str())) {
                    resolved.insert(job.id.as_str());
                }
            }
            if resolved.len() == before {
                return None;
            }
        }
        let mut history: HashMap<String, Vec<AttemptView>> = HashMap::new();
        let mut seen = HashSet::new();
        for id in &status.progress.skipped {
            if planned.remove(id.as_str()).is_none() {
                return None;
            }
        }
        attempts += status.progress.history.len();
        skips += status.progress.skipped.len();
        if attempts + skips > 256 {
            return None;
        }
        for r in status.progress.history {
            let Attempt { id, number } = r.attempt;
            if number > *planned.get(id.as_str())?
                || number == 0
                || !seen.insert((id.clone(), number))
                || !label(&r.worker)
                || !matches!(
                    r.state.as_str(),
                    "Running" | "Succeeded" | "Failed" | "Interrupted" | "Cancelled" | "TimedOut"
                )
            {
                return None;
            }
            let mut details = Vec::new();
            steps += r.steps.len();
            if steps > 512 {
                return None;
            }
            let mut checks = HashSet::new();
            for s in r.steps {
                if !label(&s.check) || !checks.insert(s.check.clone()) || s.elapsed_ms >= 1 << 53 {
                    return None;
                }
                details.push(StepView {
                    check: s.check,
                    exit: s.exit,
                    ms: s.elapsed_ms,
                });
            }
            history.entry(id).or_default().push(AttemptView {
                number,
                worker: r.worker,
                state: r.state,
                steps: details,
            });
        }
        let jobs = jobs
            .into_iter()
            .map(|job| {
                let mut attempts = history.remove(&job.id).unwrap_or_default();
                attempts.sort_by_key(|a| a.number);
                JobView {
                    skipped: status.progress.skipped.contains(&job.id),
                    id: job.id,
                    needs: job.needs,
                    limit: job.max_attempts,
                    attempts,
                }
            })
            .collect();
        cards.push(Card {
            id: status.id,
            result: status.state,
            jobs,
        });
    }
    Some(Model {
        caption: format!(
            "{} runs    /    {attempts} check attempts    /    {skips} skipped checks",
            cards.len()
        ),
        cards,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    const SAMPLE: &str = include_str!("../../samples/job-1.json");
    fn sample() -> Value {
        serde_json::from_str(SAMPLE).unwrap()
    }
    fn model(data: Value) -> Option<Model> {
        project(vec![serde_json::from_value(data).ok()?])
    }

    #[test]
    fn projects_only_display_data() {
        let mut data = sample();
        for ptr in [
            "/error",
            "/submission/repo",
            "/progress/history/0/steps/0/log",
        ] {
            *data.pointer_mut(ptr).unwrap() = json!("/private/REDACTION_SENTINEL");
        }
        data["command"] = json!("REDACTION_SENTINEL");
        let output = serde_json::to_string(&model(data).unwrap()).unwrap();
        assert!(!output.contains("SENTINEL"));
        assert!(output.contains("Interrupted") && output.contains("g64225-new15"));
    }
    #[test]
    fn projects_valid_dags_only() {
        for needs in [
            json!(["gate"]),
            json!(["slow"]),
            json!(["unknown"]),
            json!(["slow", "slow"]),
        ] {
            let mut data = sample();
            data["submission"]["plan"]["jobs"][0]["needs"] = needs;
            assert!(model(data).is_none());
        }
        let mut data = sample();
        data["progress"]["history"]
            .as_array_mut()
            .unwrap()
            .reverse();
        let output = model(data).unwrap();
        let slow = &output.cards[0].jobs[1];
        assert_eq!(slow.needs, ["gate"]);
        assert_eq!(slow.attempts[0].steps[0].exit, None);
        assert_eq!(slow.attempts[1].number, slow.limit);
    }
    #[test]
    fn rejects_duplicates_and_inconsistent_jobs() {
        let status = || serde_json::from_str(SAMPLE).unwrap();
        assert!(project(vec![status(), status()]).is_none());
        for ptr in [
            "/submission/plan/jobs",
            "/progress/history",
            "/progress/skipped",
            "/progress/history/0/steps",
        ] {
            let mut data = sample();
            let list = data.pointer_mut(ptr).unwrap().as_array_mut().unwrap();
            list.push(list[0].clone());
            assert!(model(data).is_none(), "{ptr}");
        }
        for key in ["gate", "unknown"] {
            let mut data = sample();
            data["progress"]["skipped"] = json!([key]);
            assert!(model(data).is_none());
        }
        let duplicate = SAMPLE.replacen('{', "{\"id\":\"other\",", 1);
        assert!(serde_json::from_str::<Status>(&duplicate).is_err());
    }
    #[test]
    fn rejects_unsafe_or_out_of_range_data() {
        for id in [
            "../secret",
            "<script>",
            "${code}",
            "ghp_sample",
            "SK-test",
            "",
            "a\nb",
            &"a".repeat(65),
        ] {
            let mut data = sample();
            data["id"] = json!(id);
            assert!(model(data).is_none());
        }
        for (ptr, value) in [
            ("/state", json!("unknown")),
            ("/progress/history/0/worker", json!("/tmp/foo")),
            ("/progress/history/0/attempt/number", json!(0)),
            ("/progress/history/0/attempt/number", json!(2)),
            ("/progress/history/0/steps/0/check", json!("a;b")),
            ("/progress/history/0/steps/0/elapsed_ms", json!(1u64 << 53)),
            ("/progress/history/0/steps/0/exit", json!(1u64 << 31)),
        ] {
            let mut data = sample();
            *data.pointer_mut(ptr).unwrap() = value;
            assert!(model(data).is_none(), "{ptr}");
        }
        assert!(load(&[]).is_none());
        assert!(load(&vec![PathBuf::new(); MAX_FILES + 1]).is_none());
    }
}
