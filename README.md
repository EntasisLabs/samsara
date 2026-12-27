# Samsara

**Self-hosted CI for multi-language projects.** Run jobs in parallel on one Linux machine or distribute them across your own workers.

Combine Python, Node.js, Rust, Go and Zig tests in [one workflow](examples/polyglot/.samsara/ci.gr). The [five-language example](examples/polyglot/README.md) runs two workers on one machine. For a simpler start, the Rust quickstart below needs just one worker and a local SQLite database.

Samsara records each attempt, including its logs and exit code. If a worker disconnects, another can retry the job. A late result cannot overwrite an accepted one. Checks may run more than once.

> **Early-stage software.** Run only trusted code. Use a dedicated account without secrets. Build scripts and tests run with that account’s permissions. Resource limits do not make untrusted pull requests safe. [Read the security model](SECURITY.md).

## Run your first build (Rust)

You need Linux with a working systemd user session and cgroup v2, Bash, Git, Python 3.11+, a native build toolchain and Rust 1.95+ with Cargo, rustfmt and Clippy. The first build downloads dependencies. No cloud account, database server or AI tools are required.

```bash
git clone https://github.com/EntasisLabs/samsara.git
cd samsara
bash examples/first-run.sh
```

The [script](examples/first-run.sh) creates a disposable Rust project and runs a real workflow. Look for these lines before the test log (lint and tests may finish in either order):

```text
job-1 Succeeded
format Succeeded
lint Succeeded
tests Succeeded
verify Succeeded
```

The worker runs once and exits. The script prints the directory containing the project, queue and results. See the [self-hosting guide](docs/FIRST-RUN.md) for setup checks, troubleshooting, cleanup and using your own repository.

## Define a Rust workflow

Commit `ci.gr` alongside `Cargo.lock` in your project:

```grapheme
pipeline Rust {
    job "format" { check fmt }
    job "lint" { needs "format" check clippy }
    job "tests" { needs "format" max_attempts 2 check test }
}
```

After formatting passes, lint and tests can run in parallel. Tests get two attempts total. You approve the exact Git commit, workflow path and permitted checks before submitting a run. Pushing a commit alone does not trigger a build.

## Preview the dashboard without a worker

On macOS or Linux with Git and Python 3.11+, run this from the checkout:

```sh
out=$(mktemp -d)
dashboard/demo > "$out/history.html"
echo "$out/history.html"
```

Open the printed file in a browser. Select `slow` in `job-1` to see a retry on a different worker. These are saved examples, not live results.

## Documentation

| I want to… | Start here |
| --- | --- |
| Combine languages | [Five-language example](examples/polyglot/README.md) · [Package workflows](docs/PACKAGE-GRAPHS.md) |
| Run my own Rust project | [Single-machine setup](docs/FIRST-RUN.md) · [Conditions and retries](docs/CI-CONDITIONS.md) |
| Install binaries or add machines | [Installation](docs/INSTALL.md) · [Remote workers](docs/INSTALL.md#fleet-checklist) · [Linux requirements](docs/LINUX.md) |
| Inspect results | [Command line](docs/CLI.md) · [Dashboard](dashboard/README.md) · [Storage](docs/STORAGE.md) |
| Connect other tools | [MCP adapter](mcp/README.md) · [Agent skill](skills/samsara-ci/SKILL.md) · [Editor setup](docs/DEVELOPMENT.md#vs-code-highlighting-and-completion) |
| Explore or contribute | [Verification](docs/VERIFICATION.md#two-host-results) · [Development](docs/DEVELOPMENT.md) |

## License

[Apache License 2.0](LICENSE)
