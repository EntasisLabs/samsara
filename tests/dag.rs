use rust_ci_engine::dag::{Attempt, Job, Outcome::*, Plan, Snapshot, State};

fn job(id: &str, needs: &[&str]) -> Job {
    Job {
        id: id.into(),
        needs: needs.iter().map(|s| s.to_string()).collect(),
        ..Job::default()
    }
}

fn attempt(id: &str, number: u32) -> Attempt {
    Attempt {
        id: id.into(),
        number,
    }
}

fn recover(snapshot: &Snapshot) -> Snapshot {
    serde_json::from_slice(&serde_json::to_vec(snapshot).unwrap()).unwrap()
}

#[test]
fn diamond_replays_running_and_finished_branches_before_join() {
    let jobs = [
        job("join", &["b", "a"]),
        job("b", &["root"]),
        job("a", &["root"]),
        job("root", &[]),
    ];
    let plan = Plan::new(jobs.clone()).unwrap();
    let root = plan.decide(&Snapshot::default(), 4).unwrap();
    assert_eq!(root.ready, [attempt("root", 1)]);
    let base = plan.finish(&root.next, &root.ready[0], Succeeded).unwrap();
    let fork = plan.decide(&base, 4).unwrap();
    assert_eq!(fork.ready, [attempt("a", 1), attempt("b", 1)]);
    let rebuilt = Plan::new(jobs.into_iter().rev()).unwrap();
    assert_eq!(fork, rebuilt.decide(&recover(&base), 4).unwrap());
    let half = plan.finish(&fork.next, &fork.ready[1], Succeeded).unwrap();
    let replay = rebuilt.decide(&recover(&half), 4).unwrap();
    assert_eq!(replay.next, half);
    assert!(replay.ready.is_empty() && !replay.complete);
    let both = rebuilt.finish(&half, &fork.ready[0], Succeeded).unwrap();
    let join = rebuilt.decide(&both, 4).unwrap();
    assert_eq!(join.ready, [attempt("join", 1)]);
    let done = plan.finish(&join.next, &join.ready[0], Succeeded).unwrap();
    let final_view = plan.decide(&recover(&done), 4).unwrap();
    assert!(final_view.complete && final_view.ready.is_empty());
}

#[test]
fn limits_include_prior_reservations_even_after_shrinking() {
    let plan = Plan::new([job("c", &[]), job("b", &[]), job("a", &[])]).unwrap();
    let paused = plan.decide(&Snapshot::default(), 0).unwrap();
    assert!(paused.ready.is_empty() && !paused.complete);
    let first = plan.decide(&paused.next, 2).unwrap();
    assert_eq!(first.ready, [attempt("a", 1), attempt("b", 1)]);
    for cap in 0..=2 {
        assert!(plan.decide(&first.next, cap).unwrap().ready.is_empty());
    }
    let freed = plan
        .finish(&first.next, &first.ready[0], Succeeded)
        .unwrap();
    assert_eq!(plan.decide(&freed, 2).unwrap().ready, [attempt("c", 1)]);
}

fn retry_plan() -> Plan {
    Plan::new([
        Job {
            max_attempts: 2,
            ..job("a", &[])
        },
        job("b", &["a"]),
        job("c", &["b", "z"]),
        job("z", &[]),
    ])
    .unwrap()
}

#[test]
fn exhausted_retry_skips_transitively_without_stopping_independent_work() {
    let plan = retry_plan();
    let first = plan.decide(&Snapshot::default(), 1).unwrap();
    let failed = plan.finish(&first.next, &first.ready[0], Failed).unwrap();
    let retry = plan.decide(&recover(&failed), 1).unwrap();
    assert!(retry.skipped.is_empty());
    assert_eq!(retry.ready, [attempt("a", 2)]);
    let exhausted = plan.finish(&retry.next, &retry.ready[0], Failed).unwrap();
    let independent = plan.decide(&exhausted, 2).unwrap();
    assert_eq!(independent.ready, [attempt("z", 1)]);
    assert_eq!(independent.skipped, ["b".to_owned(), "c".to_owned()].into());
    let done = plan
        .finish(&independent.next, &independent.ready[0], Succeeded)
        .unwrap();
    assert!(plan.decide(&done, 2).unwrap().complete);
}

#[test]
fn lost_worker_requires_explicit_failure_and_late_results_are_fenced() {
    let plan = retry_plan();
    let first = plan.decide(&Snapshot::default(), 1).unwrap();
    let lost = recover(&first.next);
    assert!(plan.decide(&lost, 1).unwrap().ready.is_empty());
    assert!(plan.finish(&lost, &attempt("a", 2), Succeeded).is_err());
    let expired = plan.finish(&lost, &attempt("a", 1), Failed).unwrap();
    let replacement = plan.decide(&expired, 1).unwrap();
    assert!(
        plan.finish(&replacement.next, &attempt("a", 1), Succeeded)
            .is_err()
    );
    let success = plan
        .finish(&replacement.next, &attempt("a", 2), Succeeded)
        .unwrap();
    assert!(plan.finish(&success, &attempt("a", 2), Failed).is_err());
    assert_eq!(plan.decide(&success, 1).unwrap().ready, [attempt("b", 1)]);
}

#[test]
fn cancellation_suppresses_retries_and_waits_for_running_ack() {
    let plan = retry_plan();
    let first = plan.decide(&Snapshot::default(), 2).unwrap();
    let mut stopped = plan.finish(&first.next, &attempt("a", 1), Failed).unwrap();
    stopped.cancelled = true;
    let view = plan.decide(&recover(&stopped), 3).unwrap();
    assert!(view.ready.is_empty() && !view.complete);
    assert_eq!(view.cancel, [attempt("z", 1)]);
    assert!(plan.finish(&stopped, &view.cancel[0], Succeeded).is_err());
    let ack = plan.finish(&stopped, &view.cancel[0], Cancelled).unwrap();
    let done = plan.decide(&ack, 3).unwrap();
    assert!(done.complete && done.cancel.is_empty() && done.ready.is_empty());
}

#[test]
fn cancelled_attempt_is_terminal_even_with_budget() {
    let plan = retry_plan();
    let first = plan.decide(&Snapshot::default(), 1).unwrap();
    let snapshot = plan
        .finish(&first.next, &first.ready[0], Cancelled)
        .unwrap();
    let view = plan.decide(&snapshot, 2).unwrap();
    assert_eq!(view.ready, [attempt("z", 1)]);
    assert_eq!(view.skipped.len(), 2);
}

#[test]
fn rejects_invalid_graphs_and_budgets() {
    let default: Job = serde_json::from_str(r#"{"id":"x"}"#).unwrap();
    assert_eq!(default.max_attempts, 1);
    assert_eq!(default, job("x", &[]));
    for jobs in [
        vec![job("a", &["a"])],
        vec![job("a", &["b"]), job("b", &["a"]), job("root", &[])],
        vec![job("a", &[]), job("a", &[])],
        vec![job("a", &["missing"])],
        vec![job("a", &[]), job("b", &["a", "a"])],
        vec![job(" ", &[])],
        vec![Job {
            max_attempts: 0,
            ..default
        }],
    ] {
        assert!(Plan::new(jobs).is_err());
    }
}

#[test]
fn rejects_impossible_snapshots() {
    let plan = retry_plan();
    for (id, state) in [
        ("a", State::Running(0)),
        ("a", State::Finished(3, Failed)),
        ("unknown", State::Running(1)),
        ("b", State::Finished(1, Succeeded)),
    ] {
        let snapshot = Snapshot {
            jobs: [(id.to_owned(), state)].into(),
            cancelled: false,
        };
        assert!(plan.decide(&snapshot, 1).is_err());
        assert!(plan.finish(&snapshot, &attempt(id, 1), Succeeded).is_err());
    }
}

#[test]
fn waiting_does_not_block_other_jobs_or_burn_retries() {
    let plan = Plan::new([
        Job {
            max_attempts: 2,
            ..job("a", &[])
        },
        job("b", &[]),
    ])
    .unwrap();
    let d = plan
        .decide_matching(&Snapshot::default(), 1, |id| id == "b")
        .unwrap();
    assert_eq!(d.ready, [attempt("b", 1)]);
    assert!(!d.next.jobs.contains_key("a"));
    let done = plan.finish(&d.next, &d.ready[0], Succeeded).unwrap();
    let waiting = plan.decide_matching(&done, 1, |_| false).unwrap();
    assert!(!waiting.complete);
    assert_eq!(waiting.next, done);
    let d = plan.decide(&done, 1).unwrap();
    let failed = plan.finish(&d.next, &attempt("a", 1), Failed).unwrap();
    assert_eq!(
        plan.decide_matching(&failed, 1, |_| false).unwrap().next,
        failed
    );
    assert_eq!(plan.decide(&failed, 1).unwrap().ready, [attempt("a", 2)]);
}

#[test]
fn review_gate_pauses_and_settles() {
    let plan = Plan::new([
        job("render", &[]),
        job("review", &["render"]),
        job("publish", &["review"]),
        job("parallel", &[]),
    ])
    .unwrap();
    let d1 = plan.decide(&Snapshot::default(), 2).unwrap();
    let s1 = plan.finish(&d1.next, &attempt("render", 1), Succeeded).unwrap();
    let s1 = plan.finish(&s1, &attempt("parallel", 1), Succeeded).unwrap();
    let d2 = plan.decide(&s1, 1).unwrap();
    assert_eq!(d2.ready, [attempt("review", 1)]);

    // Pause at review gate: not complete, publish stays blocked.
    let paused = plan.pause_for_review(&d2.next, &attempt("review", 1)).unwrap();
    let d_wait = plan.decide(&paused, 1).unwrap();
    assert!(!d_wait.complete);
    assert!(d_wait.ready.is_empty());
    assert_eq!(d_wait.awaiting_review, [attempt("review", 1)]);

    // Approve -> unblocks publish.
    let approved = plan.settle_review(&paused, &attempt("review", 1), true).unwrap();
    let d3 = plan.decide(&approved, 1).unwrap();
    assert_eq!(d3.ready, [attempt("publish", 1)]);
    let done = plan.finish(&d3.next, &attempt("publish", 1), Succeeded).unwrap();
    assert!(plan.decide(&done, 1).unwrap().complete);

    // Reject -> skips publish and completes graph.
    let rejected = plan.settle_review(&paused, &attempt("review", 1), false).unwrap();
    let d_rej = plan.decide(&rejected, 1).unwrap();
    assert!(d_rej.complete);
    assert!(d_rej.skipped.contains("publish"));
}
