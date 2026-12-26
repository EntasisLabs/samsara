use serde::{Deserialize, Serialize};

pub const CONTRACT_VERSION: u32 = 1;
macro_rules! record {
    ($name:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $(pub $field: $ty),* }
    };
}
record!(Source {
    repository: String,
    revision: String
});
record!(Environment {
    os: String,
    arch: String,
    toolchain: String,
    image_revision: String
});
record!(Limits {
    timeout_ms: u64,
    memory_bytes: u64,
    cpu_millis: u32,
    max_processes: u32,
    max_log_bytes: u64
});
record!(Step { id: String, capability: String, argv: Vec<String>, limits: Limits });
record!(Job { id: String, needs: Vec<String>, steps: Vec<Step> });
record!(Workflow { id: String, grapheme_source: String, entrypoint: String, jobs: Vec<Job> });
record!(RunRequest {
    version: u32,
    run_id: String,
    source: Source,
    environment: Environment,
    workflow: Workflow
});
record!(AttemptIdentity {
    worker_id: String,
    native_job_id: String,
    native_attempt: u32
});
record!(LogReference {
    uri: String,
    sha256: String,
    bytes: u64,
    truncated: bool
});
record!(ArtifactReference {
    path: String,
    sha256: String,
    bytes: u64
});
record!(StepResult { step_id: String, state: TerminalState, exit_code: Option<i32>, logs: Vec<LogReference> });
record!(JobResult { job_id: String, state: TerminalState, attempt: Option<AttemptIdentity>, environment: Environment, steps: Vec<StepResult>, artifacts: Vec<ArtifactReference> });
record!(RunResult { version: u32, run_id: String, source: Source, workflow: Workflow, state: TerminalState, jobs: Vec<JobResult> });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalState {
    Success,
    Failure,
    Cancelled,
    Skipped,
    TimedOut,
}

/// Stable precedence: failure > timed_out > cancelled > skipped > success.
/// Empty collections are skipped, never green.
pub fn aggregate(states: impl IntoIterator<Item = TerminalState>) -> TerminalState {
    use TerminalState::*;
    states
        .into_iter()
        .max_by_key(|s| match s {
            Success => 0,
            Skipped => 1,
            Cancelled => 2,
            TimedOut => 3,
            Failure => 4,
        })
        .unwrap_or(Skipped)
}
