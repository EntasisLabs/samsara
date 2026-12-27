# Samsara

**Durable CI for trusted Rust repositories.** Define checks in [Grapheme](https://github.com/EntasisLabs/grapheme), run independent jobs in parallel, and inspect what happened on every attempt.

If a worker disappears halfway through a build, Samsara can recover the run. [Stasis](https://github.com/EntasisLabs/stasis) keeps the checkpoint and decides which worker may commit a result. A check can run more than once, but a late worker cannot overwrite the winner.

For typed `step` workflows and tool-based scheduling, see [package graphs on the native worker](docs/PACKAGE-GRAPHS.md). Existing Rust `check` workflows remain supported.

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

## Quickstart: inspect CI from an agent

**No shell access needed.** Medousa and other MCP clients can use the same
[stdio adapter](mcp/README.md). On the trusted coordinator, [install the matching
pair](docs/INSTALL.md) with `--with-mcp` or extract the private archive. Configure
the client's `samsara` server to launch this command with separate arguments:

```sh
python3 -I "$prefix/share/samsara/mcp/samsara_mcp.py" \
  --cli "$prefix/bin/samsara" --state "$CI_STATE"
```

Use canonical absolute paths and an existing private (0700) coordinator directory
containing `jobs.db`. Keep SQLite local even when workers are remote. Do not set
`SAMSARA_SURREAL_CONFIG`. Only connect clients trusted to inspect any run there.

Call `samsara_status` with `{"run_id":"job-1","include_failures":true}` (replace
`job-1` with a real ID). Only `Succeeded` is green. The last check and exit code
help locate a failure, not prove its cause. Submit and cancel each require separate,
one-attempt approvals. For Medousa see the [Grapheme query](mcp/status.gr);
registration and gateway policy are operator responsibilities.

**No existing store?** [Run the disposable dogfood test](docs/VERIFICATION.md#shared-mcp-and-dogfood)
to see a failed Cargo test and a corrected run through MCP, without fleet access.
Or follow [First graph](docs/FIRST-RUN.md) to configure a coordinator.

### Shell alternative: portable skill or [JSON CLI](docs/CLI.md)

[**samsara-ci**](skills/samsara-ci/SKILL.md) is a portable Agent Skill. No Medousa account, plugin or agent SDK required. From a trusted Samsara checkout, copy the whole folder into your client's skill directory (example for clients that scan `.agents/skills`):

```bash
mkdir -p "$HOME/.agents/skills"
cp -R -i skills/samsara-ci "$HOME/.agents/skills/"
```

Reload skills in your client. For a shell agent without skill discovery, point it directly at `skills/samsara-ci/SKILL.md`. Try a saved failure offline with Python 3.11+:

```bash
python3 -I skills/samsara-ci/scripts/summary.py < dashboard/samples/job-3.json
```

For live use, [install the matching pair](docs/INSTALL.md) and [configure the coordinator](docs/FIRST-RUN.md). Put the trusted prefix’s `bin` first on `PATH` and set `CI_STATE` to the operator-provided absolute private state directory. `SAMSARA_HOME` is for checkout fallback. Only grant shell access to trusted agents: the skill is guidance, not an access boundary.

## Private local release and validation

From this checkout with Python 3.11+, set `prefix` to a trusted absolute installation path and `out` to a **new** directory in a private parent. Use a matching checkout: only the two executables come from the installation. The [installer](packaging/install.py) stages them with preflight, skill, MCP and [license](LICENSE), not state or other prefix contents.

```bash
set -eu
umask 077
python3 packaging/install.py --bin-dir "$prefix/bin" --release-dir "$out"
(cd "$out" && shasum -a 256 -c SHA256SUMS && tar xzf samsara.tar.gz)
mv "$out/samsara" "$out/relocated pair"
python3 -I tests/interop/accept.py "$out/relocated pair/bin/samsara"
```

Use `sha256sum -c SHA256SUMS` on Linux. Repeat with another output directory and compare archives with `cmp` (same inputs, Python and compression library). The checksum detects corruption, not authenticity. Keep these platform-specific, unsigned archives and probe logs private.

See [verification](docs/VERIFICATION.md) for versioned staging and what each probe establishes.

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

### VS Code: highlighting and completion

Install the Grapheme VS Code extension and open the folder containing `grapheme.toml`. Samsara itself and the [mounted `rustci` template](docs/LINUX.md#grapheme-ci-capability-rfc-0021) already include it. For another project, run one of these from the Samsara checkout (Python 3.11+, no Rust build):

```sh
./ci editor-setup ../my-project                          # existing ci.gr
./ci editor-setup ../new-project --template rustworkspace # also create a pipeline
```

Commit `grapheme.toml` and `samsara-syntax.gr` alongside `ci.gr`. Setup never replaces files. If you already have a config, add `syntax = "samsara-syntax.gr"` under `[project]` and rerun. If you need another syntax, use a separate workflow folder instead.

Open `ci.gr` and trigger suggestions after `check ` inside a job. Restart the Grapheme language server if the file was already open. LSP 0.16.0 may incorrectly report “program contains no executable definitions” for workflow-only files.

## Build and preview

Use Rust 1.95+, Cargo, Bash, Git and a native build toolchain. The first build fetches pinned dependencies. The Grapheme compiler is embedded.

```sh
cargo build --locked
./ci plan stasis workflows/short.gr
```

This prints the source, compiled representation and planned commands for a built-in single-job example. It does not submit work. Use `graph-submit` for repository workflows, not `plan` or the offline JSON validator.

## Optional SurrealDB job store (experimental)

SQLite (`jobs.db`) remains the default. For Stasis over WebSocket, save this JSON outside the checkout as `$HOME/.config/samsara/store.json`:

```json
{"endpoint":"ws://127.0.0.1:8000","namespace":"samsara","database":"lab"}
```

```sh
cargo build --locked --bin native --features surreal-ws
export SAMSARA_SURREAL_CONFIG="$HOME/.config/samsara/store.json"
```

Use the same settings for every submitter, coordinator, queue worker and status command. `./ci` passes the absolute config path to systemd workers, not fleet agents. Invalid configuration or connection failure does not select SQLite. Unset the variable to switch back; no jobs are migrated. Evidence and checkouts remain local.

`ws://` is unencrypted. Use loopback or an encrypted tunnel to a dedicated instance. For Stasis root authentication add an `auth` object with `username` and `password` strings; restrict the file to mode 0600. Same-user build code can read it, so never use shared or production credentials.

### Distributed benchmark: Linux and Windows via WSL

The [lab guide](linux/LAB.md) shows how to run a fixed CPU workload against a shared queue and check each winning result against a local baseline. Start with 10 jobs before scaling to 100 or 1,000. The benchmark requires the opt-in `bench` patch in the guide.

In one lab series, **1,150 jobs produced 1,150 verified results**. The queue recovered after a worker was killed, the network tunnel disconnected and the test database restarted. One job needed a second attempt.

The largest batch took **12 minutes 20 seconds** including verification. Linux finished 988 jobs and WSL finished 12. This demonstrates recovery, not balanced scheduling or a speedup over one host. The tests did not cover overnight operation or host reboots.

## Operating limits

Samsara is an early-stage, self-hosted engine. Live workers use Linux user systemd and cgroup v2. Separate from the benchmark, [two-host repository runs](docs/RFC-0002.md) built on Terra and tested on Venus: Grapheme 355 passed and Stasis 851 passed, both with fresh builds and suites. Those were older pins. The [current three-repository exercise](examples/dogfood/README.md) has local admission evidence, not a fleet pass. Live Medousa gateway execution is also pending. The coordinator owns SQLite; workers do not share the file.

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
