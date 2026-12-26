# Conditional Grapheme jobs

```grapheme
pipeline Rust {
    job "lint" { max_attempts 2 check clippy }
    job "diagnostics" { needs "lint" when failure check test }
}
```

`when` accepts one bare keyword, at most once per job, and requires at least
one `needs`. It applies to all **direct** dependencies, not the entire run.

| Condition | Launch rule |
| --- | --- |
| `success` (default) | All succeeded. Skip immediately if any failed permanently, was cancelled or skipped. |
| `failure` | All settled and at least one exhausted its attempts. A skip or cancellation alone does not count. |
| `always` | All settled, including skipped or individually cancelled jobs. |

A skipped job is terminal without an attempt. Its dependents see a skip, not
an inherited failure. To wait for a particular ancestor even if an intermediate
job skips early, name that ancestor directly. `max_attempts` includes the first
attempt. A retryable failure is pending, not settled; a successful retry replaces
it. Handlers use the same attempt rules as other jobs.

Run cancellation (`Snapshot.cancelled`) overrides every condition and retry.
Persist the flag monotonically. Jobs suppressed by this flag are not synthetic
skips. Cancel `Decision.cancel` attempts until acknowledged via `finish` with
`Outcome::Cancelled`; other late outcomes are rejected. Individual attempt
cancellation is terminal without retry but does not set the run flag.

## Runner integration

`planner::compile_conditional_graph(profile: &str, text: &str)` returns
`anyhow::Result<(GraphPlan, rust_ci_engine::dag::Plan)>`.

```rust
let (graph, schedule) = planner::compile_conditional_graph(profile, text)?;
let decision = schedule.decide(&snapshot, parallelism).map_err(anyhow::Error::msg)?;
```

Use `graph.jobs` for fixed steps and **the returned schedule** for dispatch.
`compile` and `compile_graph` reject explicit `when`, even `when success`.
`dag::Plan::new` remains success-only; rebuilding from the job descriptors
alone would lose conditions. `schedule.conditions()` gives the explicit
`BTreeMap<String, dag::Condition>` by reference. For direct DAG callers,
`dag::Plan::with_conditions(jobs, conditions)` takes that map by value.

Atomically reserve `decision.next` and enqueue `decision.ready` against the
input revision. Persist `schedule.finish(&snapshot, &attempt, outcome)` against
the current revision. On restart, recompile the same approved workflow text
(not the entry-prefixed `graph.source`) under the same profile and compiler,
verify plan identity including IR, then decide from the saved snapshot. Skips
are re-derived; running reservations are not relaunched.

`decision.outcome()` returns `None` until complete, including while paused with
work remaining. Terminal precedence: run or job cancellation, exhausted failure,
then success. Skips are neutral; passing diagnostics never clears a failure.

## Copy-ready templates

Copy `capabilities/ci/templates/<name>/ci.gr` into your workflow location.
These graph examples require the conditional API; they are not registered
`ci init` shortcuts or new execution profiles.

- `rustworkspace` (`rust`): run formatting and strict Clippy independently, then collect test results regardless of either outcome.
- `rustdiagnostics` (`rust`): retry lint once; distinguish normal tests from diagnostic tests after a quality failure.
- `stasisparallel` (`stasis`): independent core and simulation lanes, each gated on its own lint.

`cargo test --locked --offline --bin native condition_tests` compiles the
examples through Grapheme and checks scheduling without executing workload commands.
