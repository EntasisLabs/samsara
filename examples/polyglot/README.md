# One workflow, five test suites

The standalone repository root is this directory. Each suite tests doubling a
negative integer. Cargo and Go use ordinary project files at the root; Python
unittest and Node discover tests in subdirectories; Zig takes a typed test root.
There are no third-party project dependencies. Only `.samsara/ci.gr` defines CI.

## Run the five-language workflow

Use a trusted checkout, an executable temporary directory outside Git trees,
Git, Python 3.9+, Node 20+, Rust with Cargo lock format 4 support, a system
linker, Go 1.20+ and Zig with `zig test`. Use the Rust version required by
Samsara to build the engine. From the Samsara root:

```sh
cargo build --locked --bin native --bin universal --bin samsara-worker
python3 examples/polyglot/accept.py
```

Use `--bin-dir /absolute/path/to/target/debug` for another build. The native
binary must implement package-aware `graph-submit` and `graph-local`; the old
Rust-only native binary rejects the registry. No service, SSH or system install
is required. This is a local fleet of processes, not a multi-host test.

The harness compiles twice, checks all five exact argv vectors and package
pins, rejects an invalid argument per language and a changed package, then
creates a disposable Git commit and a separate private operator directory.
It copies the [catalog](../../packages/README.md), writes temporary `registry.json`
and `workers.json`, and pins available executables by absolute path and SHA-256.
With all tools present, `a` provides Python, Rust and Zig; `b` provides Node
and Go. Cargo uses `rustup which cargo` when available so the worker can find
sibling rustc and rustdoc without the user's HOME. Use trusted toolchains:
executable hashes do not cover their transitive dependencies or sandbox tests.

In the operator directory the harness calls `native graph-submit poly FULL_OID 2`,
`native graph-local coordinator a b` and `native graph-status ID`. A full pass
requires a successful graph, no skips, exactly one successful first attempt per
job with its expected check and exit zero, and placement on both workers.
The temporary repository, policy and run data are removed on exit.

## Partial coverage and baseline comparison

```sh
python3 examples/polyglot/accept.py --available
python3 examples/polyglot/accept.py --proof --available
```

Default mode fails on missing tools. `--available` still verifies the five-job
plan, prints each missing tool and requires at least two toolchains. Native
smoke removes unavailable jobs only from the temporary workflow copy before
committing. A `PARTIAL` result is **not** five-language acceptance.

`--proof` explicitly selects the older `universal run` path with separate
`samsara-worker` process slots, not native scheduling. It retains the original
workflow, checks placement and exact successful jobs and expects exit 3
(waiting) if a tool is missing. Only this mode pins a temporary operator-owned
Python launcher as `cargo`, because the older worker clears PATH entirely.
The launcher uses the selected toolchain directory and `/usr/bin:/bin`, then
executes Cargo with unchanged arguments. Use a Python executable path without
spaces for its shebang. There is no automatic fallback from native to proof.
