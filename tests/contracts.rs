use rust_ci_engine::{admission::*, contract::*, validation::*};
fn request() -> RunRequest {
    serde_json::from_str(include_str!("../examples/request.json")).unwrap()
}
fn result(state: TerminalState) -> RunResult {
    let q = request();
    RunResult {
        version: 1,
        run_id: q.run_id,
        source: q.source,
        workflow: q.workflow,
        state,
        jobs: vec![JobResult {
            job_id: "check".into(),
            state,
            attempt: Some(AttemptIdentity {
                worker_id: "worker-1".into(),
                native_job_id: "native-job".into(),
                native_attempt: 1,
            }),
            environment: q.environment,
            steps: vec![StepResult {
                step_id: "cargo-check".into(),
                state,
                exit_code: match state {
                    TerminalState::Success => Some(0),
                    TerminalState::Failure => Some(1),
                    _ => None,
                },
                logs: if state == TerminalState::Skipped {
                    vec![]
                } else {
                    vec![LogReference {
                        uri: "cas:log".into(),
                        sha256: "a".repeat(64),
                        bytes: 12,
                        truncated: false,
                    }]
                },
            }],
            artifacts: if state == TerminalState::Skipped {
                vec![]
            } else {
                vec![ArtifactReference {
                    path: "build/output".into(),
                    sha256: "b".repeat(64),
                    bytes: 123,
                }]
            },
        }],
    }
}
// Authored records only: native identity strings here are not execution receipts.
fn partial_result() -> (RunRequest, RunResult) {
    let mut q = request();
    let mut later = q.workflow.jobs[0].steps[0].clone();
    later.id = "later".into();
    q.workflow.jobs[0].steps.push(later);
    let mut r = result(TerminalState::Success);
    r.workflow = q.workflow.clone();
    r.state = TerminalState::Skipped;
    r.jobs[0].state = TerminalState::Skipped;
    r.jobs[0].steps.push(StepResult {
        step_id: "later".into(),
        state: TerminalState::Skipped,
        exit_code: None,
        logs: vec![],
    });
    (q, r)
}
#[test]
fn partial_execution_requires_native_identity_even_when_aggregate_skipped() {
    let (q, mut r) = partial_result();
    validate_result(&r, &q).unwrap();
    r.jobs[0].attempt = None;
    assert!(validate_result(&r, &q).is_err());
}
#[test]
fn blocked_dependent_requires_every_step_skipped_even_with_identity() {
    for prerequisite in [
        TerminalState::Failure,
        TerminalState::Cancelled,
        TerminalState::TimedOut,
        TerminalState::Skipped,
    ] {
        let (mut q, mut r) = partial_result();
        let mut dependent_spec = q.workflow.jobs[0].clone();
        dependent_spec.id = "after".into();
        dependent_spec.needs = vec!["check".into()];
        q.workflow.jobs.push(dependent_spec);
        let mut dependent = r.jobs[0].clone();
        dependent.job_id = "after".into();
        r.jobs[0].state = prerequisite;
        r.jobs[0].steps[0].state = prerequisite;
        r.jobs[0].steps[0].exit_code = if prerequisite == TerminalState::Failure {
            Some(1)
        } else {
            None
        };
        if prerequisite == TerminalState::Skipped {
            r.jobs[0].steps[0].logs.clear();
            r.jobs[0].artifacts.clear();
            r.jobs[0].attempt = None;
        }
        r.jobs.push(dependent);
        r.workflow = q.workflow.clone();
        r.state = aggregate(r.jobs.iter().map(|j| j.state));
        assert!(validate_result(&r, &q).is_err(), "{prerequisite:?}");
        for step in &mut r.jobs[1].steps {
            step.state = TerminalState::Skipped;
            step.exit_code = None;
            step.logs.clear();
        }
        r.jobs[1].artifacts.clear();
        r.jobs[1].attempt = None;
        validate_result(&r, &q).unwrap();
    }
}
#[test]
fn unstarted_skips_cannot_carry_execution_evidence() {
    let q = request();
    let r: RunResult =
        serde_json::from_str(include_str!("../examples/skipped-result.json")).unwrap();
    validate_result(&r, &q).unwrap();
    for identity in [None, result(TerminalState::Success).jobs[0].attempt.clone()] {
        let mut logs = r.clone();
        logs.jobs[0].attempt = identity.clone();
        logs.jobs[0].steps[0].logs = result(TerminalState::Success).jobs[0].steps[0].logs.clone();
        assert!(validate_result(&logs, &q).is_err());
        let mut artifacts = r.clone();
        artifacts.jobs[0].attempt = identity.clone();
        artifacts.jobs[0].artifacts = result(TerminalState::Success).jobs[0].artifacts.clone();
        assert!(validate_result(&artifacts, &q).is_err());
        let mut valid = r.clone();
        valid.jobs[0].attempt = identity;
        validate_result(&valid, &q).unwrap();
    }
    let (q, mut partial) = partial_result();
    partial.jobs[0].steps[1].logs = partial.jobs[0].steps[0].logs.clone();
    assert!(validate_result(&partial, &q).is_err());
}
fn policy(q: &RunRequest) -> AdmissionPolicy {
    AdmissionPolicy {
        execution_enabled: true,
        isolation_verified: true,
        trusted_repositories: vec![q.source.repository.clone()],
        trusted_workflows: vec![q.workflow.clone()],
        supported_environment: Some(q.environment.clone()),
        capabilities: vec!["ci.command.v1".into()],
        ceiling: Some(q.workflow.jobs[0].steps[0].limits.clone()),
    }
}
#[test]
fn roundtrip_request_and_all_terminal_results() {
    let q = request();
    validate_request(&q).unwrap();
    assert_eq!(
        q,
        serde_json::from_str(&serde_json::to_string(&q).unwrap()).unwrap()
    );
    for state in [
        TerminalState::Success,
        TerminalState::Failure,
        TerminalState::Cancelled,
        TerminalState::Skipped,
        TerminalState::TimedOut,
    ] {
        let r = result(state);
        validate_result(&r, &q).unwrap();
        assert_eq!(
            r,
            serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap()
        );
    }
}
#[test]
fn rejects_mutable_abbreviated_or_invalid_revisions() {
    for rev in [
        "main",
        "a7814f4",
        "HEAD",
        "",
        &"A".repeat(40),
        &"g".repeat(64),
        &"a".repeat(41),
    ] {
        let mut q = request();
        q.source.revision = rev.into();
        assert!(validate_request(&q).is_err(), "{rev}");
    }
    assert!(full_revision(&"1".repeat(64)));
}
#[test]
fn rejects_unknown_fields_and_contract_versions() {
    let mut value = serde_json::to_value(request()).unwrap();
    value["secrets"] = serde_json::json!({"TOKEN":"forbidden"});
    assert!(serde_json::from_value::<RunRequest>(value).is_err());
    let mut q = request();
    q.version = 2;
    assert!(validate_request(&q).is_err());
}
#[test]
fn rejects_empty_duplicate_and_cyclic_workflows() {
    let mut q = request();
    q.workflow.jobs.clear();
    assert!(validate_request(&q).is_err());
    let mut q = request();
    q.workflow.jobs.push(q.workflow.jobs[0].clone());
    assert!(validate_request(&q).is_err());
    let mut q = request();
    let mut j = q.workflow.jobs[0].clone();
    j.id = "test".into();
    j.needs = vec!["check".into()];
    q.workflow.jobs[0].needs = vec!["test".into()];
    q.workflow.jobs.push(j);
    assert!(validate_request(&q).is_err());
    let mut q = request();
    q.workflow.jobs[0].needs = vec!["absent".into()];
    assert!(validate_request(&q).is_err());
}
#[test]
fn rejects_invalid_steps_and_zero_limits() {
    let mut q = request();
    q.workflow.jobs[0].steps[0].argv.clear();
    assert!(validate_request(&q).is_err());
    let mut q = request();
    q.workflow.jobs[0].steps[0].capability = "ci.publish".into();
    assert!(validate_request(&q).is_err());
    let mut q = request();
    q.workflow.jobs[0].steps[0].limits.timeout_ms = 0;
    assert!(validate_request(&q).is_err());
    let mut q = request();
    let duplicate = q.workflow.jobs[0].steps[0].clone();
    q.workflow.jobs[0].steps.push(duplicate);
    assert!(validate_request(&q).is_err());
}
#[test]
fn aggregate_is_conservative_and_order_independent() {
    use TerminalState::*;
    assert_eq!(aggregate([]), Skipped);
    assert_eq!(aggregate([Success, Success]), Success);
    assert_eq!(aggregate([Success, Skipped]), Skipped);
    assert_eq!(aggregate([Failure, TimedOut, Cancelled]), Failure);
    assert_eq!(aggregate([Cancelled, TimedOut, Failure]), Failure);
    assert_eq!(aggregate([Cancelled, TimedOut]), TimedOut);
    assert_eq!(aggregate([Success, Cancelled]), Cancelled);
}
#[test]
fn rejects_fake_green_provenance_exit_or_missing_identity() {
    let q = request();
    let mut r = result(TerminalState::Failure);
    r.state = TerminalState::Success;
    assert!(validate_result(&r, &q).is_err());
    let mut r = result(TerminalState::Success);
    r.jobs[0].steps[0].exit_code = Some(1);
    assert!(validate_result(&r, &q).is_err());
    let mut r = result(TerminalState::Success);
    r.source.revision = "c".repeat(40);
    assert!(validate_result(&r, &q).is_err());
    let mut r = result(TerminalState::Success);
    r.jobs[0].attempt = None;
    assert!(validate_result(&r, &q).is_err());
    let mut r = result(TerminalState::Success);
    r.jobs[0].environment.toolchain = "other".into();
    assert!(validate_result(&r, &q).is_err());
}
#[test]
fn rejects_log_overflow_bad_artifacts_and_partial_results() {
    let q = request();
    let mut r = result(TerminalState::Success);
    r.jobs[0].steps[0].logs[0].bytes = u64::MAX;
    assert!(validate_result(&r, &q).is_err());
    for path in ["../secret", "/secret", "x/../secret", "x\\secret"] {
        let mut r = result(TerminalState::Success);
        r.jobs[0].artifacts[0].path = path.into();
        assert!(validate_result(&r, &q).is_err());
    }
    let mut r = result(TerminalState::Success);
    r.jobs[0].steps.clear();
    assert!(validate_result(&r, &q).is_err());
}
#[test]
fn failed_prerequisite_requires_skip() {
    let mut q = request();
    let mut j = q.workflow.jobs[0].clone();
    j.id = "after".into();
    j.needs = vec!["check".into()];
    q.workflow.jobs.push(j);
    let mut r = result(TerminalState::Failure);
    r.workflow = q.workflow.clone();
    let mut j = r.jobs[0].clone();
    j.job_id = "after".into();
    j.state = TerminalState::Success;
    j.steps[0].state = TerminalState::Success;
    j.steps[0].exit_code = Some(0);
    r.jobs.push(j);
    assert!(validate_result(&r, &q).is_err());
    r.jobs[1].state = TerminalState::Skipped;
    r.jobs[1].steps[0].state = TerminalState::Skipped;
    r.jobs[1].steps[0].exit_code = None;
    r.jobs[1].attempt = None;
    r.jobs[1].steps[0].logs.clear();
    r.jobs[1].artifacts.clear();
    validate_result(&r, &q).unwrap();
}
#[test]
fn admission_is_explicit_bounded_and_exact_source_trusted() {
    let q = request();
    assert!(admit(q.clone(), &AdmissionPolicy::default()).is_err());
    let p = policy(&q);
    assert!(admit(q.clone(), &p).is_ok());
    let mut changed = q.clone();
    changed.workflow.grapheme_source.push_str(" untrusted");
    assert!(admit(changed, &p).is_err());
    let mut p = policy(&q);
    p.ceiling.as_mut().unwrap().max_log_bytes = 1;
    assert!(admit(q.clone(), &p).is_err());
    let mut p = policy(&q);
    p.isolation_verified = false;
    assert!(admit(q, &p).is_err());
}
#[test]
fn placeholders_never_execute_or_validate_grapheme() {
    use rust_ci_engine::{executor::*, grapheme_host::*};
    struct NotCancelled;
    impl Cancellation for NotCancelled {
        fn is_cancelled(&self) -> bool {
            false
        }
    }
    let q = request();
    let run = admit(q.clone(), &policy(&q)).unwrap();
    let a = result(TerminalState::Success).jobs[0]
        .attempt
        .clone()
        .unwrap();
    assert!(
        UnimplementedExecutor
            .execute_job(&run, "check", &a, &NotCancelled)
            .is_err()
    );
    assert!(
        UnimplementedGrapheme
            .validate_workflow(&q.workflow)
            .is_err()
    );
    assert!(UnimplementedGrapheme.execute(&run, &a).is_err());
}

#[test]
fn same_workflow_id_does_not_allow_changed_source() {
    let q = request();
    let mut r = result(TerminalState::Success);
    r.workflow.grapheme_source.push_str("changed");
    assert!(validate_result(&r, &q).is_err());
}
#[test]
fn stasis_placeholder_operations_all_fail() {
    use rust_ci_engine::stasis_adapter::*;
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    fn ready<T>(future: impl Future<Output = T>) -> T {
        let mut context = Context::from_waker(Waker::noop());
        match pin!(future).poll(&mut context) {
            Poll::Ready(v) => v,
            Poll::Pending => panic!("placeholder must not wait"),
        }
    }
    let q = request();
    let run = admit(q.clone(), &policy(&q)).unwrap();
    assert!(ready(UnimplementedStasis.submit(&run)).is_err());
    assert!(ready(UnimplementedStasis.inspect("native-run")).is_err());
    assert!(ready(UnimplementedStasis.cancel("native-run")).is_err());
}

#[test]
fn unsuccessful_step_skips_remaining_and_rejects_zero_attempt() {
    let mut q = request();
    let mut step = q.workflow.jobs[0].steps[0].clone();
    step.id = "later".into();
    q.workflow.jobs[0].steps.push(step);
    let mut r = result(TerminalState::Failure);
    r.workflow = q.workflow.clone();
    let mut later = r.jobs[0].steps[0].clone();
    later.step_id = "later".into();
    later.state = TerminalState::Success;
    later.exit_code = Some(0);
    r.jobs[0].steps.push(later);
    assert!(validate_result(&r, &q).is_err());
    r.jobs[0].steps[1].state = TerminalState::Skipped;
    r.jobs[0].steps[1].exit_code = None;
    r.jobs[0].steps[1].logs.clear();
    validate_result(&r, &q).unwrap();
    r.jobs[0].attempt.as_mut().unwrap().native_attempt = 0;
    assert!(validate_result(&r, &q).is_err());
}
