# Samsara

**Durable CI for trusted Rust repositories.** Define checks in [Grapheme](https://github.com/EntasisLabs/grapheme), run independent jobs in parallel, and inspect what happened on every attempt.

If a worker disappears halfway through a build, Samsara can recover the run. [Stasis](https://github.com/EntasisLabs/stasis) keeps the checkpoint and decides which worker may commit a result. A check can run more than once, but a late worker cannot overwrite the winner.

## See a run in two minutes

On macOS or Linux with Git and Python 3.11+, render the included run history. No server, account or Rust build required.

```sh
git clone https://github.com/EntasisLabs/samsara.git
cd samsara
out=$(mktemp -d)
dashboard/demo > "$out/history.html"
echo "$out/history.html"
```

Open that file in a browser. Expand `job-1` and select `slow` to see a retry on a different worker. Compare `job-3`, where a failing check exhausts both attempts and its dependent job skips. These are saved examples, not new builds.

## Write a workflow

Commit a `ci.gr` alongside your Rust project and its lockfile:

```grapheme
pipeline Rust {
    job "format" { check fmt }
    job "lint" { needs "format" check clippy }
    job "tests" { needs "format" max_attempts 2 check test }
    job "audit" { needs "tests" when always check fmt }
}
```

After formatting passes, lint and tests can run concurrently. Tests get **two attempts total**. The audit waits for tests, even if they fail. A passing audit does not erase that failure.

The operator approves a local repository, exact commit, workflow path and allowed checks. The workflow selects checks, not arbitrary shell commands. See [Run your first graph](docs/FIRST-RUN.md) for a complete Linux example.

## Build and preview

Use Rust 1.95+, Cargo, Bash, Git and a native build toolchain. The first build fetches pinned dependencies. The Grapheme compiler is embedded.

```sh
cargo build --locked
./ci plan stasis workflows/short.gr
```

This prints the source, compiled representation and planned commands for a built-in single-job example. It does not submit work. Use `graph-submit` for repository workflows, not `plan` or the offline JSON validator.

## Operating limits

Samsara is an early-stage, self-hosted engine. Live workers use Linux user systemd and cgroup v2. The tested fleet topology is multiple processes on one host. The local SQLite database is not a shared multi-host queue.

**Run trusted, secret-free code only.** Cargo build scripts and tests execute as the worker user. Resource limits are not a sandbox for public pull requests. Logs may contain sensitive data. Read the [security model](SECURITY.md) before running a worker.

## Documentation

| Task | Guide |
| --- | --- |
| Register a repository and run checks | [First graph](docs/FIRST-RUN.md) · [Conditions and retries](docs/CI-CONDITIONS.md) |
| Understand the execution model | [Architecture](docs/SDK-MAPPING.md) · [Offline contract](docs/CONTRACT-v1.md) |
| Operate workers and inspect results | [Linux profiles](docs/LINUX.md) · [Storage and cache](docs/STORAGE.md) · [Dashboard](dashboard/README.md) |
| Reproduce recovery tests or contribute | [Verification](docs/VERIFICATION.md) · [Development](docs/DEVELOPMENT.md) |

## License

[Apache License 2.0](LICENSE)
