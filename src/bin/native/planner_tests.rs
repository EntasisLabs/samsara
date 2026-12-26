use super::*;

const DIAMOND: &str = include_str!("../../../workflows/diamond.gr");
const RUST_SHORT: &str = include_str!("../../../workflows/rust.gr");

#[test]
fn diamond() -> Result<()> {
    let plan = compile_graph("rust", DIAMOND)?;
    assert_eq!(plan.source, format!("{ENTRY}\n{DIAMOND}"));
    assert_eq!(plan.ir["$ir"], "grapheme-ext/1");
    assert_eq!(
        plan.ir["extensions"][0]["items"][2]["children"][1]["slots"]["count"],
        2
    );
    assert_eq!(plan, compile_graph("rust", DIAMOND)?);
    let expected: &[(&str, &[&str], u32, &[&str])] = &[
        ("format", &[], 1, &["fmt"]),
        ("lint", &["format"], 1, &["clippy"]),
        ("tests", &["format"], 2, &["test"]),
        ("verify", &["lint", "tests"], 1, &["fmt", "clippy"]),
    ];
    assert_eq!(plan.jobs.len(), expected.len());
    for (job, &(id, needs, attempts, checks)) in plan.jobs.iter().zip(expected) {
        assert_eq!(job.id, id);
        assert_eq!(job.needs, needs);
        assert_eq!(job.max_attempts, attempts);
        assert!(
            job.steps
                .iter()
                .map(|step| step.id.as_str())
                .eq(checks.iter().copied())
        );
    }
    Ok(())
}

#[test]
fn shorthand_matches_explicit_jobs_and_fixed_arguments() -> Result<()> {
    for (profile, short, long) in [
        ("stasis", SHORT, LONG),
        (
            "engine",
            WORKSPACE,
            r#"pipeline Engine { job "native" { check lint check test } }"#,
        ),
        (
            "rust",
            RUST_SHORT,
            r#"pipeline Rust { job "native" { check fmt check clippy check test } }"#,
        ),
    ] {
        assert_eq!(
            compile_graph(profile, short)?.jobs,
            compile_graph(profile, long)?.jobs
        );
    }
    let plan = compile_graph("rust", RUST_SHORT)?;
    let steps = &plan.jobs[0].steps;
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0].argv, ["cargo", "fmt", "--all", "--", "--check"]);
    assert_eq!(
        steps[1].argv,
        [
            "cargo",
            "clippy",
            "--workspace",
            "--all-targets",
            "--locked",
            "--",
            "-D",
            "warnings"
        ]
    );
    assert_eq!(steps[2].argv, ["cargo", "test", "--workspace", "--locked"]);
    Ok(())
}

#[test]
fn forward_references_preserve_declaration_order() -> Result<()> {
    let plan = compile_graph(
        "rust",
        r#"pipeline Rust {
        job "last" { needs "first" max_attempts 10 check test check fmt }
        job "first" { check clippy }
    }"#,
    )?;
    let last = &plan.jobs[0];
    assert_eq!(last.id, "last");
    assert_eq!(last.needs, ["first"]);
    assert_eq!(last.max_attempts, 10);
    assert_eq!(last.steps[0].id, "test");
    assert_eq!(last.steps[1].id, "fmt");
    Ok(())
}

#[test]
fn rejects_invalid_graphs() {
    for body in [
        "",
        r#"job "x" {}"#,
        r#"job "" { check fmt }"#,
        r#"job "../x" { check fmt }"#,
        r#"job "x" { check fmt } job "x" { check test }"#,
        r#"job "x" { needs "missing" check fmt }"#,
        r#"job "x" { needs "x" check fmt }"#,
        r#"job "x" { check fmt } job "y" { needs "x" needs "x" check test }"#,
        r#"job "x" { check fmt } job "y" { needs "z" check test } job "z" { needs "y" check fmt }"#,
        r#"job "x" { max_attempts 0 check fmt }"#,
        r#"job "x" { max_attempts 11 check fmt }"#,
        r#"job "x" { max_attempts 1 max_attempts 2 check test }"#,
        r#"job "x" { max_attempts "2" check fmt }"#,
        r#"job "x" { check test check test }"#,
        r#"job "x" { check lint_core }"#,
        r#"job "x" { check lint }"#,
        r#"job "x" { check shell }"#,
        r#"job "x" { check test run "echo hi" }"#,
    ] {
        assert!(
            compile_graph("rust", &format!("pipeline Rust {{ {body} }}")).is_err(),
            "accepted {body}"
        );
    }
}

#[test]
fn rejects_profile_confusion_and_extra_declarations() {
    for (profile, text) in [
        ("unknown", RUST_SHORT),
        ("rust", SHORT),
        ("engine", RUST_SHORT),
        ("rust", "rustci Rust { suite workspace }"),
        ("rust", "rustci Rust { suite rust suite rust }"),
        ("rust", "rustci Rust {}"),
        (
            "engine",
            r#"pipeline Engine { job "native" { check fmt } }"#,
        ),
        ("rust", &format!("{DIAMOND}\n{RUST_SHORT}")),
        (
            "rust",
            &format!("{DIAMOND}\nquery extra on Any {{ core.echo(message: \"x\") }}"),
        ),
    ] {
        assert!(
            compile_graph(profile, text).is_err(),
            "accepted {profile}: {text}"
        );
    }
}

#[test]
fn legacy_api_never_flattens_graphs_or_discards_policy() -> Result<()> {
    assert!(compile("rust", RUST_SHORT).is_err());
    for source in [
        LONG.replace("check lint_core", "max_attempts 1 check lint_core"),
        LONG.replace("check lint_core", "max_attempts 2 check lint_core"),
        LONG.replace(
            "check test_sim",
            r#"} job "second" { needs "native" check test_sim"#,
        ),
    ] {
        compile_graph("stasis", &source)?;
        assert!(compile("stasis", &source).is_err());
    }
    Ok(())
}

#[test]
fn compiled_diamond_retries_only_tests_before_join() {
    use rust_ci_engine::dag::{self, Attempt, Outcome::*, Snapshot, State};

    let graph = compile_graph("rust", DIAMOND).unwrap();
    let plan = dag::Plan::new(graph.jobs.into_iter().map(|job| dag::Job {
        id: job.id,
        needs: job.needs,
        max_attempts: job.max_attempts,
    }))
    .unwrap();
    let attempt = |id: &str, number| Attempt {
        id: id.into(),
        number,
    };
    let decide = |snapshot: &Snapshot| plan.decide(snapshot, 2).unwrap();

    let root = decide(&Snapshot::default());
    assert_eq!(root.ready, [attempt("format", 1)]);
    let formatted = plan.finish(&root.next, &root.ready[0], Succeeded).unwrap();
    let fork = decide(&formatted);
    assert_eq!(fork.ready, [attempt("lint", 1), attempt("tests", 1)]);

    let linted = plan.finish(&fork.next, &fork.ready[0], Succeeded).unwrap();
    assert!(decide(&linted).ready.is_empty());
    let failed = plan.finish(&linted, &fork.ready[1], Failed).unwrap();
    let retry = decide(&failed);
    assert_eq!(retry.ready, [attempt("tests", 2)]);
    assert_eq!(retry.next.jobs["lint"], State::Finished(1, Succeeded));

    let tested = plan
        .finish(&retry.next, &retry.ready[0], Succeeded)
        .unwrap();
    let join = decide(&tested);
    assert_eq!(join.ready, [attempt("verify", 1)]);
    let verified = plan.finish(&join.next, &join.ready[0], Succeeded).unwrap();
    let done = decide(&verified);
    assert!(done.complete && done.ready.is_empty() && done.skipped.is_empty());
}
