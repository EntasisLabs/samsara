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
