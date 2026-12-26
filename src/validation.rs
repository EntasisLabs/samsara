use crate::{CiResult, contract::*};
use std::collections::{BTreeMap, BTreeSet};

pub fn full_revision(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn nonempty(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains('\0')
}
fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b))
}
fn require(ok: bool, why: &str) -> CiResult<()> {
    if ok { Ok(()) } else { Err(why.into()) }
}
pub fn validate_request(r: &RunRequest) -> CiResult<()> {
    require(
        r.version == CONTRACT_VERSION,
        "unsupported contract version",
    )?;
    require(id(&r.run_id), "invalid run identity")?;
    require(
        nonempty(&r.source.repository) && full_revision(&r.source.revision),
        "source requires repository and full lowercase Git revision",
    )?;
    validate_environment(&r.environment)?;
    let w = &r.workflow;
    require(
        id(&w.id) && nonempty(&w.grapheme_source) && id(&w.entrypoint),
        "invalid workflow identity/source/entrypoint",
    )?;
    require(!w.jobs.is_empty(), "empty workflow")?;
    let mut jobs = BTreeMap::new();
    for j in &w.jobs {
        require(
            id(&j.id) && jobs.insert(j.id.as_str(), j).is_none(),
            "invalid/duplicate job",
        )?;
        require(!j.steps.is_empty(), "empty job")?;
        let mut steps = BTreeSet::new();
        for s in &j.steps {
            require(id(&s.id) && steps.insert(&s.id), "invalid/duplicate step")?;
            require(s.capability == "ci.command.v1", "unsupported capability")?;
            require(
                !s.argv.is_empty() && s.argv.iter().all(|v| nonempty(v)),
                "invalid argv",
            )?;
            validate_limits(&s.limits)?;
        }
    }
    let mut ready = BTreeSet::new();
    for j in &w.jobs {
        let mut needs = BTreeSet::new();
        require(
            j.needs
                .iter()
                .all(|n| n != &j.id && jobs.contains_key(n.as_str()) && needs.insert(n)),
            "invalid/duplicate dependency",
        )?;
    }
    loop {
        let before = ready.len();
        for j in &w.jobs {
            if j.needs.iter().all(|n| ready.contains(n)) {
                ready.insert(j.id.clone());
            }
        }
        if ready.len() == jobs.len() {
            return Ok(());
        }
        require(ready.len() != before, "dependency cycle")?;
    }
}
pub fn validate_environment(e: &Environment) -> CiResult<()> {
    require(
        [&e.os, &e.arch, &e.toolchain, &e.image_revision]
            .into_iter()
            .all(|v| nonempty(v)),
        "incomplete environment/toolchain identity",
    )
}
pub fn validate_limits(l: &Limits) -> CiResult<()> {
    require(
        l.timeout_ms > 0
            && l.memory_bytes > 0
            && l.cpu_millis > 0
            && l.max_processes > 0
            && l.max_log_bytes > 0,
        "all resource/timeout/log limits must be positive",
    )
}
pub fn validate_result(r: &RunResult, request: &RunRequest) -> CiResult<()> {
    validate_request(request)?;
    require(
        r.version == CONTRACT_VERSION
            && r.run_id == request.run_id
            && r.source == request.source
            && r.workflow == request.workflow,
        "result provenance mismatch",
    )?;
    require(
        r.jobs.len() == request.workflow.jobs.len(),
        "incomplete job results",
    )?;
    let mut seen = BTreeSet::new();
    for j in &r.jobs {
        let spec = request
            .workflow
            .jobs
            .iter()
            .find(|s| s.id == j.job_id)
            .ok_or("unknown job result")?;
        require(seen.insert(&j.job_id), "duplicate job result")?;
        validate_environment(&j.environment)?;
        require(
            j.environment == request.environment,
            "execution environment mismatch",
        )?;
        require(j.steps.len() == spec.steps.len(), "incomplete step results")?;
        if let Some(a) = &j.attempt {
            require(
                [&a.worker_id, &a.native_job_id]
                    .into_iter()
                    .all(|v| nonempty(v)),
                "empty native identity",
            )?;
            require(a.native_attempt > 0, "native attempt must be positive")?;
        } else {
            require(
                j.state == TerminalState::Skipped
                    && j.steps.iter().all(|s| s.state == TerminalState::Skipped),
                "executed step/job requires native attempt identity",
            )?;
        }
        let mut step_seen = BTreeSet::new();
        for s in &j.steps {
            let ss = spec
                .steps
                .iter()
                .find(|x| x.id == s.step_id)
                .ok_or("unknown step result")?;
            require(step_seen.insert(&s.step_id), "duplicate step result")?;
            require(
                match s.state {
                    TerminalState::Success => s.exit_code == Some(0),
                    TerminalState::Failure => s.exit_code != Some(0),
                    _ => s.exit_code.is_none(),
                },
                "inconsistent terminal exit code",
            )?;
            require(
                s.state != TerminalState::Skipped || s.logs.is_empty(),
                "skipped step cannot carry execution logs",
            )?;
            let mut bytes = 0u64;
            for log in &s.logs {
                require(
                    nonempty(&log.uri) && digest(&log.sha256),
                    "invalid log reference",
                )?;
                bytes = bytes.checked_add(log.bytes).ok_or("log byte overflow")?;
            }
            require(bytes <= ss.limits.max_log_bytes, "log limit exceeded")?;
        }
        let mut blocked = false;
        for step in &spec.steps {
            let state = j
                .steps
                .iter()
                .find(|s| s.step_id == step.id)
                .ok_or("missing step")?
                .state;
            if blocked {
                require(
                    state == TerminalState::Skipped,
                    "remaining steps must skip after unsuccessful step",
                )?;
            }
            blocked |= state != TerminalState::Success;
        }
        require(
            j.state == aggregate(j.steps.iter().map(|s| s.state)),
            "job aggregate mismatch",
        )?;
        require(
            j.steps.iter().any(|s| s.state != TerminalState::Skipped) || j.artifacts.is_empty(),
            "all-skipped job cannot carry execution artifacts",
        )?;
        for a in &j.artifacts {
            require(
                !a.path.is_empty()
                    && !a.path.starts_with('/')
                    && !a.path.contains('\\')
                    && a.path.split('/').all(|p| !matches!(p, "" | "." | ".."))
                    && digest(&a.sha256),
                "invalid artifact reference",
            )?;
        }
    }
    for spec in &request.workflow.jobs {
        let job = r
            .jobs
            .iter()
            .find(|j| j.job_id == spec.id)
            .ok_or("missing job")?;
        if spec.needs.iter().any(|n| {
            r.jobs
                .iter()
                .any(|j| &j.job_id == n && j.state != TerminalState::Success)
        }) {
            require(
                job.state == TerminalState::Skipped
                    && job.steps.iter().all(|s| s.state == TerminalState::Skipped),
                "dependent job and all steps must skip unsuccessful prerequisite",
            )?;
        }
    }
    require(
        r.state == aggregate(r.jobs.iter().map(|j| j.state)),
        "run aggregate mismatch",
    )
}
fn digest(s: &str) -> bool {
    s.len() == 64 && full_revision(s)
}
