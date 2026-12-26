# Samsara on Linux: fixed profiles

For a new repository use the [graph tutorial](FIRST-RUN.md). The commands below describe the separate single-job compatibility profiles.

## Grapheme CI capability (RFC-0021)

Build with `cargo build --locked`. The host embeds the compiler from Grapheme
`891d6b6d3897b6beec4bf43bdea3e052ee18cb20` and the CI syntax catalog. No CLI
installation is needed for jobs. Use a CLI built at the same revision to
scaffold a template. In a project with `capabilities/ci` mounted as `ci`
(no grants), run `grapheme ci init example --template rustci`. To test the
local mount and both plans with that CLI on PATH, run `./linux/check-template`.

```bash
./ci plan engine example/ci.gr
./ci plan stasis workflows/stasis.gr
./ci plan stasis workflows/short.gr
```

`plan` is local preview only; it takes a trusted fragment, prepends the
capability query (the compiler requires an executable definition), and prints
source, `grapheme-ext/1` and commands. The query is never executed. The two
Stasis forms have different source and IR but must lower to identical argv.
Only one `native` job is supported. `syntax.gr` defines the vocabulary;
`src/bin/native/planner.rs` owns the allowed tasks and suite expansion;
`src/compat.json` defines the fixed argv through the automation SDK. No freeform shell, repository paths or runtime capability grants.

`./ci submit stasis` selects the embedded long form; `./ci submit rustci`
selects the shorthand. Both are gated against the pinned native workflow.
`./ci submit engine` runs the scaffolded workspace template against the
engine itself at `737abea9f29c6712724f390d2e98db7da98a5abd` in the build
checkout (requires the Git object and cached dependencies). Use `./ci result`
and the offline inspector for engine jobs; `linux/verify` is Stasis-specific.
Use a fresh absolute CI_STATE per workload. Keep the binary and pins fixed
until the queue drains. Existing queued builds without a plan fail closed;
finish old queues with their old worker first. The synthetic fault profiles
are not extension workloads.

Stasis stores the plan with the job. On each claim the worker recompiles the
approved embedded text and compares source, IR and commands before admission.
`plan.json` records the IR and `request.json` records the execution contract.
Changing a preview file does not change a queued job or authorize execution.

## Operator runbook

Trusted local code only. Linux with user systemd and delegated cgroup v2 memory,
CPU and PID controllers, Bash, Git, tar, Python 3.10+, Rust >=1.95
with Clippy, native build dependencies and the pinned commit in
`~/entasis-labs/stasis`. Tested with stable Rust 1.96. The execution runtime
uses Stasis 0.19.0. The **workload** is a pinned Stasis 0.15.0
`66a3027a76e1efa0ab4ab198844a4f42d5913d45`, not upstream tip. Review both
`REV` and `linux/native.txt` when advancing the pin. The four commands are
from `.github/workflows/native.yml` at that revision; no nightly, WASM,
GitHub checkout or artifact upload. This is not a general YAML interpreter.

```bash
cargo build --locked
# Only if dependencies aren't already cached, prime without touching the source:
src=$(mktemp -d)
git -C ~/entasis-labs/stasis archive 66a3027a76e1efa0ab4ab198844a4f42d5913d45 | tar xf - -C "$src"
(cd "$src" && cargo fetch --locked --target x86_64-unknown-linux-gnu)

id=$(./ci submit stasis)
./ci work mini1
./ci inspect "$id"
./linux/verify "$id"   # CI gate: nonzero on pending, failure or missing evidence
```

`work NAME` polls once for the next eligible job, not a specific ID. Success of
that command is **not** success of the job. `./ci cancel ID` revokes it;
`./ci result ID` returns the durable winning JSON only on success. State is
`.ci/` (or absolute `CI_STATE`); retain the DB, WAL, and attempt directories.
Each start records worker, native ID and attempt. Stasis history counts settled
attempts, not starts: direct cancellation revokes the grant and records a
cancellation, not an extra completed attempt. Check `started` separately.
Attempt directories are diagnostic, never authority. `linux/verify` compares
the winner to disk, validates the contract and exact commands, hashes every
log and requires actual tests. Shared Cargo cache is disposable; source is a
fresh Git archive. Offline Cargo resolution does not sandbox build scripts.

## Worker lifecycle and fault tests

1. See the [v1 contract](CONTRACT-v1.md) for offline validation.
2. `native` uses fixed profiles here; the
   operator pins source and task permissions. The Grapheme compiler produces
   extension IR; the runner maps checks to argv without shell interpolation.
   The generic JSON CLI and placeholder adapters remain deliberately offline.
3. Keep Stasis responsible for claims, heartbeats, stale recovery, cancellation
   and fenced commits. One systemd service per worker invocation cleans up
   descendants on exit, including SIGKILL. Caps: 9 GiB, 512 tasks, six CPUs,
   one hour per service, 20 minutes per native step, 16 MiB retained per log
   (polled; temporary overshoot possible). Not a hostile-code boundary.
4. Run `./linux/faults` on Linux after build. It uses a fresh target directory,
   real clocks and unique units. Includes failure, timeout, cancellation,
   concurrent submissions/consumers, pause-resume across lease expiry and
   SIGKILL recovery. No database edits. No reboot or host-wide stress needed.
5. Gate changes on `cargo fmt --all --check`, `cargo clippy --locked --all-targets
   -- -D warnings`, `cargo test --locked`, the faults suite and real CI above.
6. Start two independent workers on this host with distinct names. For
   unattended polling, run `while ./ci work mini2; do sleep 2; done` alongside
   the first worker. A subsequent poll recovers expired work after lease and
   backoff. Execution can repeat; stale workers cannot publish a winner.
   Next for multi-host: use a network-capable Stasis backend and shared
   immutable evidence, not SQLite on NFS. No daemon installed by this runner.
