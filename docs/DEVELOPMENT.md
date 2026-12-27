# Developing Samsara

Use Rust 1.95 or later, Git, a C toolchain, Bash and Python 3.11+. Install rustfmt and Clippy for the active toolchain. From the repository root:

```sh
cargo fetch --locked
cargo fmt --all -- --check
cargo build --locked
cargo test --workspace --locked
python3 -B -m unittest discover -s dashboard
```

Use `--offline` after dependencies are cached. The `./ci` wrapper expects `target/debug/native`. Run [verification](VERIFICATION.md) for scheduling, storage or worker changes.

## Two entry points

- `./ci` drives the native runner. Start with the [graph tutorial](FIRST-RUN.md).
- `cargo run --locked -- validate examples/request.json` checks the offline v1 envelope only. `inspect examples/request.json examples/skipped-result.json` accepts a caller-provided fixture, not proof of execution. JSON `submit` deliberately exits 2 without queueing. See the [contract](CONTRACT-v1.md).

## Contributing

Describe the behavior change and failure case in your pull request. Add a regression test and include commands, platform and results. For changes to approval, retries or evidence, test rejection and recovery as well as success. Keep generated state, local dependency overrides, credentials and raw logs out of commits. Report vulnerabilities [privately](../SECURITY.md).

## VS Code: highlighting and completion

Install the Grapheme VS Code extension and open the folder containing `grapheme.toml`. Samsara itself and the [mounted `rustci` template](LINUX.md#grapheme-ci-capability-rfc-0021) already include it. For another project, run one of these from the Samsara checkout (Python 3.11+, no Rust build):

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
