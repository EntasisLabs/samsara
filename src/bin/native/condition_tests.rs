use super::*;
use dag::{Condition, Outcome::*, Snapshot, State};

#[test]
fn typed_conditions() -> Result<()> {
    for (word, condition) in [
        ("success", Condition::Success),
        ("failure", Condition::Failure),
        ("always", Condition::Always),
    ] {
        let source = format!(
            r#"pipeline Rust {{ job "a" {{ check fmt }} job "b" {{ needs "a" when {word} check test }} }}"#
        );
        let (graph, plan) = compile_conditional_graph("rust", &source)?;
        assert_eq!(plan.conditions()["b"], condition);
        assert_eq!(
            graph.ir["extensions"][0]["items"][1]["children"][1]["slots"]["outcome"],
            word
        );
        assert!(compile_graph("rust", &source).is_err());
    }
    Ok(())
}

const DIAGNOSTICS: &str = include_str!("../../../capabilities/ci/templates/rustdiagnostics/ci.gr");
const WORKSPACE_CHECKS: &str =
    include_str!("../../../capabilities/ci/templates/rustworkspace/ci.gr");
const PARALLEL: &str = include_str!("../../../capabilities/ci/templates/stasisparallel/ci.gr");

#[test]
fn reject_invalid_when() {
    for clause in [
        "when unknown",
        "when",
        "when 1",
        "when \"failure\"",
        "when always when failure",
        "when success when success",
        "when failure check lint_core",
    ] {
        let source = WORKSPACE_CHECKS.replace("when always", clause);
        assert!(
            compile_conditional_graph("rust", &source).is_err(),
            "{source}"
        );
    }
    for word in ["success", "failure", "always"] {
        let source = format!(r#"pipeline Engine {{ job "native" {{ when {word} check test }} }}"#);
        assert!(compile_conditional_graph("engine", &source).is_err());
        assert!(compile("engine", &source).is_err());
    }
}

#[test]
fn templates_preserve_fixed_checks() -> Result<()> {
    for (profile, source, expected) in [
        ("rust", DIAGNOSTICS, &["fmt", "clippy", "test", "test"][..]),
        ("rust", WORKSPACE_CHECKS, RUST),
        ("stasis", PARALLEL, STASIS),
    ] {
        let (graph, _) = compile_conditional_graph(profile, source)?;
        assert_eq!(graph.jobs.len(), expected.len());
        for (job, task) in graph.jobs.iter().zip(expected) {
            assert_eq!(job.steps, [step(task, expected)?]);
        }
    }
    Ok(())
}

fn attempt(id: &str, number: u32) -> dag::Attempt {
    dag::Attempt {
        id: id.into(),
        number,
    }
}

#[test]
fn retry_then_restart_with_mixed_outcomes() {
    let compile_plan = || compile_conditional_graph("rust", DIAGNOSTICS).unwrap().1;
    let plan = compile_plan();
    let initial = plan.decide(&Snapshot::default(), 3).unwrap();
    let failed = plan
        .finish(&initial.next, &attempt("lint", 1), Failed)
        .unwrap();
    let retry = plan.decide(&failed, 3).unwrap();
    assert_eq!(retry.ready, [attempt("lint", 2)]);
    assert!(retry.skipped.is_empty());
    let exhausted = plan.finish(&retry.next, &retry.ready[0], Failed).unwrap();
    let wait = plan.decide(&exhausted, 3).unwrap();
    assert!(wait.ready.is_empty() && wait.skipped.contains("tests"));
    assert_eq!(wait.outcome(), None);
    let mut impossible = exhausted.clone();
    impossible
        .jobs
        .insert("diagnostic-tests".into(), State::Running(1));
    assert!(plan.decide(&impossible, 3).is_err());
    let settled = plan
        .finish(&exhausted, &attempt("format", 1), Succeeded)
        .unwrap();
    let launch = plan.decide(&settled, 3).unwrap();
    assert_eq!(launch.ready, [attempt("diagnostic-tests", 1)]);
    let saved = serde_json::to_vec(&launch.next).unwrap();
    let restored = serde_json::from_slice(&saved).unwrap();
    let restarted = compile_plan();
    let replay = restarted.decide(&restored, 3).unwrap();
    assert!(replay.ready.is_empty());
    assert_eq!(replay.skipped, launch.skipped);
    let done = restarted
        .finish(&restored, &launch.ready[0], Succeeded)
        .unwrap();
    assert_eq!(restarted.decide(&done, 3).unwrap().outcome(), Some(Failed));
}

#[test]
fn always_waits_for_skips_and_cancellation_is_not_failure() {
    let source = DIAGNOSTICS.replace("job \"format\"", r#"job "final" { needs "tests" needs "diagnostic-tests" when always check fmt } job "format""#);
    let (_, plan) = compile_conditional_graph("rust", &source).unwrap();
    for outcome in [Cancelled, Succeeded] {
        let initial = plan.decide(&Snapshot::default(), 3).unwrap();
        let first = plan
            .finish(&initial.next, &attempt("lint", 1), outcome)
            .unwrap();
        assert!(plan.decide(&first, 3).unwrap().ready.is_empty());
        let settled = plan
            .finish(&first, &attempt("format", 1), Succeeded)
            .unwrap();
        let branch = plan.decide(&settled, 3).unwrap();
        assert!(branch.skipped.contains("diagnostic-tests"));
        let last = if outcome == Succeeded {
            assert_eq!(branch.ready, [attempt("tests", 1)]);
            let tested = plan
                .finish(&branch.next, &branch.ready[0], Succeeded)
                .unwrap();
            plan.decide(&tested, 3).unwrap()
        } else {
            assert!(branch.skipped.contains("tests"));
            branch
        };
        assert_eq!(last.ready, [attempt("final", 1)]);
        let done = plan.finish(&last.next, &last.ready[0], Succeeded).unwrap();
        assert_eq!(plan.decide(&done, 3).unwrap().outcome(), Some(outcome));
    }
}

#[test]
fn run_cancellation_suppresses_always() {
    let (_, plan) = compile_conditional_graph("rust", WORKSPACE_CHECKS).unwrap();
    let initial = plan.decide(&Snapshot::default(), 3).unwrap();
    let failed = plan
        .finish(&initial.next, &attempt("lint", 1), Failed)
        .unwrap();
    let mut settled = plan
        .finish(&failed, &attempt("format", 1), Succeeded)
        .unwrap();
    assert_eq!(plan.decide(&settled, 0).unwrap().outcome(), None);
    assert_eq!(
        plan.decide(&settled, 3).unwrap().ready,
        [attempt("tests", 1)]
    );
    settled.cancelled = true;
    let stopped = plan.decide(&settled, 3).unwrap();
    assert!(stopped.ready.is_empty());
    assert_eq!(stopped.outcome(), Some(Cancelled));
}

#[test]
fn every_pair_of_terminal_outcomes_selects_only_matching_branches() {
    let (_, plan) = compile_conditional_graph("rust", DIAGNOSTICS).unwrap();
    for a in [Succeeded, Failed, Cancelled] {
        for b in [Succeeded, Failed, Cancelled] {
            let snapshot = Snapshot {
                jobs: [
                    ("format".into(), State::Finished(1, a)),
                    ("lint".into(), State::Finished(2, b)),
                ]
                .into(),
                cancelled: false,
            };
            let decision = plan.decide(&snapshot, 2).unwrap();
            let expected = if [a, b].contains(&Failed) {
                vec![attempt("diagnostic-tests", 1)]
            } else if [a, b].contains(&Cancelled) {
                vec![]
            } else {
                vec![attempt("tests", 1)]
            };
            assert_eq!(decision.ready, expected);
            assert_eq!(decision.skipped.len(), 2 - expected.len());
            assert_eq!(decision.complete, expected.is_empty());
        }
    }
}
