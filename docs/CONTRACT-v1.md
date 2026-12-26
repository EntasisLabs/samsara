# Offline JSON contract v1

This describes the offline validator, not the [live graph runner](FIRST-RUN.md).

JSON envelope `version` must be 1; unknown fields fail closed.
All record fields below are public. Records derive Debug, Clone, PartialEq, Eq,
Serialize, Deserialize and use `deny_unknown_fields`. Option fields serialize as
null when absent; consumers must validate after deserialization. This is a CI
manifest binding existing Grapheme source to bounded native calls, not a new
workflow language/compiler or a distributed runtime.

## Exact Rust field signatures (`src/contract.rs`)

```rust
pub const CONTRACT_VERSION: u32 = 1;
pub struct Source {
    pub repository: String,
    pub revision: String,
}
pub struct Environment {
    pub os: String,
    pub arch: String,
    pub toolchain: String,
    pub image_revision: String,
}
pub struct Limits {
    pub timeout_ms: u64,
    pub memory_bytes: u64,
    pub cpu_millis: u32,
    pub max_processes: u32,
    pub max_log_bytes: u64,
}
pub struct Step {
    pub id: String,
    pub capability: String,
    pub argv: Vec<String>,
    pub limits: Limits,
}
pub struct Job {
    pub id: String,
    pub needs: Vec<String>,
    pub steps: Vec<Step>,
}
pub struct Workflow {
    pub id: String,
    pub grapheme_source: String,
    pub entrypoint: String,
    pub jobs: Vec<Job>,
}
pub struct RunRequest {
    pub version: u32,
    pub run_id: String,
    pub source: Source,
    pub environment: Environment,
    pub workflow: Workflow,
}
pub struct AttemptIdentity {
    pub worker_id: String,
    pub native_job_id: String,
    pub native_attempt: u32,
}
pub struct LogReference {
    pub uri: String,
    pub sha256: String,
    pub bytes: u64,
    pub truncated: bool,
}
pub struct ArtifactReference {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}
pub struct StepResult {
    pub step_id: String,
    pub state: TerminalState,
    pub exit_code: Option<i32>,
    pub logs: Vec<LogReference>,
}
pub struct JobResult {
    pub job_id: String,
    pub state: TerminalState,
    pub attempt: Option<AttemptIdentity>,
    pub environment: Environment,
    pub steps: Vec<StepResult>,
    pub artifacts: Vec<ArtifactReference>,
}
pub struct RunResult {
    pub version: u32,
    pub run_id: String,
    pub source: Source,
    pub workflow: Workflow,
    pub state: TerminalState,
    pub jobs: Vec<JobResult>,
}
pub enum TerminalState { Success, Failure, Cancelled, Skipped, TimedOut }
```

Terminal states serialize as `success`, `failure`, `cancelled`, `skipped`,
`timed_out`. They are terminal outcomes only, not replacements for Stasis
queued/running/lease lifecycle. Ordered aggregation is failure > timed_out >
cancelled > skipped > success; empty collections are skipped. All jobs/steps must
be present exactly once in a terminal result, including skipped ones. Unsuccessful
prerequisites force dependent jobs AND ALL their steps to skip, even when the
job has a native identity; a success+skipped aggregate cannot satisfy this gate. Jobs with no successful execution
must never fabricate success. Success requires exit_code Some(0); failure permits
nonzero exit or None (launch/preparation error). Other states require None, so a
racing native exit must be reconciled before reporting. Every non-skipped job OR any non-skipped step
requires the native worker/job/attempt identity, independently of aggregate state.
A success+skipped job is legitimately partial execution, aggregates to skipped,
and MUST retain identity. An all-skipped job may omit identity or retain an
already allocated native identity; identity alone is not proof execution started.

Skipped means that step did not execute: exit_code must be None and logs must be
empty, including skipped tails of partially executed jobs. All-skipped jobs are
unstarted execution records and MUST have empty artifacts, with or without
identity. No logs/artifacts may be smuggled into an identity-free skipped record.
Logs for orchestration/preparation diagnostics belong outside skipped-step
execution logs (no separate diagnostic channel is introduced in v1). Partially
executed jobs may retain logs only on non-skipped steps and job artifacts under
the required native identity and existing shape checks. Success, failure,
cancelled and timed_out records still require identity, including launch errors;
none of these states proves stored content, cleanup or native authenticity.

RunResult repeats the exact Workflow; validation rejects source/entrypoint/manifest
changes even when workflow ID is unchanged.

Source revision is full lowercase 40-hex Git SHA-1 or 64-hex Git SHA-256; refs,
short IDs and uppercase are rejected. Repository is an opaque operator-approved
locator. Structural validation cannot prove commit existence, source cleanliness,
submodule/LFS immutability or that checkout matches revision: source executor must.
Environment records OS, arch, exact toolchain and operator image/config identity;
result environment must match request (no implicit worker-specific substitution).
Limits are positive per-step wall timeout milliseconds, memory bytes, CPU quota in
millicores (1000 = one CPU), process count and retained combined log bytes.

Steps execute in manifest order, without shell interpolation. The concrete host
must skip remaining steps after unsuccessful execution (also checked on results) and bind every Grapheme
call to a declared job/step exactly once; structural validation is not this proof.
Host registration allows only `ci.command.v1` initially. Workflows have nonempty
exact source and entrypoint, unique nonempty job/step IDs, nonempty argv and jobs,
and a valid acyclic dependency DAG. Admitted workflow equality includes its whole
source, manifest, bounds and entrypoint, not just an attacker-selected name.

Logs record durable URI, SHA256, byte count and truncation, bounded across each
step. Artifact references have relative paths without traversal and SHA256. Run,
source, workflow, job and native attempt supply provenance; storage must check
content hashes and fence commits through native Stasis lifecycle. Shape validation
does not attest stored bytes or cleanup. See [local storage](STORAGE.md); runner integration is pending.
Native attempt is Stasis JobContext.attempt (positive u32), not a new attempt ID.
Job ID maps from JobContext.job_id; worker identity comes from the configured native
worker boundary because JobContext has no public worker_id getter.
No lease/fence tokens, retry controller or distributed scheduler are duplicated.

## Exact public function and trait signatures

`CiResult<T> = Result<T, String>` is provisional app error reporting, not a native
SDK error replacement. `AdmittedRun` has a private request field and only the
`admit` constructor below. Its accessor borrows immutable request data.

```rust
pub type CiResult<T> = Result<T, String>;
pub fn aggregate(states: impl IntoIterator<Item = TerminalState>) -> TerminalState;
pub fn full_revision(s: &str) -> bool;
pub fn validate_request(r: &RunRequest) -> CiResult<()>;
pub fn validate_environment(e: &Environment) -> CiResult<()>;
pub fn validate_limits(l: &Limits) -> CiResult<()>;
pub fn validate_result(r: &RunResult, request: &RunRequest) -> CiResult<()>;
pub fn admit(request: RunRequest, policy: &AdmissionPolicy) -> CiResult<AdmittedRun>;
impl AdmittedRun { pub fn request(&self) -> &RunRequest; }
pub trait RunStore {
    async fn submit(&self, run: &AdmittedRun) -> CiResult<String>;
    async fn inspect(&self, native_run_id: &str) -> CiResult<Option<RunResult>>;
    async fn cancel(&self, native_run_id: &str) -> CiResult<()>;
}
pub trait Cancellation { fn is_cancelled(&self) -> bool; }
pub trait NativeExecutor {
    fn execute_job(&self, run: &AdmittedRun, job_id: &str,
        attempt: &AttemptIdentity, cancel: &dyn Cancellation) -> CiResult<JobResult>;
}
pub trait WorkflowHost {
    fn validate_workflow(&self, workflow: &Workflow) -> CiResult<()>;
    fn execute(&self, run: &AdmittedRun, attempt: &AttemptIdentity) -> CiResult<RunResult>;
}
pub struct AdmissionPolicy {
    pub execution_enabled: bool,
    pub trusted_repositories: Vec<String>,
    pub trusted_workflows: Vec<Workflow>,
    pub supported_environment: Option<Environment>,
    pub capabilities: Vec<String>,
    pub ceiling: Option<Limits>,
    pub isolation_verified: bool,
}
```

RunStore is async to match Stasis, not a dyn-dispatch trait. NativeExecutor and
WorkflowHost are synchronous to match the Grapheme host boundary; adapters must
not block a Tokio worker or confuse dropping a wait with subprocess termination.
The run-level WorkflowHost seam must resolve per-job native identities through
Stasis; the supplied attempt is its orchestration attempt, not a replacement for
all job attempts. NativeExecutor receives the job's own native identity.
All UnimplementedStasis/UnimplementedExecutor/UnimplementedGrapheme methods return
Err, including Grapheme validation. AdmissionPolicy defaults deny everything.
Admission validates all requested resource limits against explicit operator
ceilings and exact environment/capabilities, with verified isolation required.
It is an eligibility decision, not proof the placeholder executor exists.

## Offline CLI

`validate REQUEST.json`: structural schema/DAG/bounds checks; explicitly does not
compile Grapheme. `submit REQUEST.json`: structural checks then always exits 2
without enqueueing. `inspect REQUEST.json RESULT.json`: validates provenance and
aggregate semantics then prints offline record, never claims authenticity or
successful execution. Error/usage exit 2, successful validation/inspection exit 0.
Terminal CI state must be read from the result, not inspection command exit code.
