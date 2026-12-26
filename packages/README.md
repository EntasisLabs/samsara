# Samsara automation catalog (SDK 1)

This directory is operator input, not a workflow manifest. Use the whole catalog
or select the desired pins and their sibling files. The planner resolves flat
operation names, not package imports. From the Samsara checkout:

```sh
export GRAPHEME_AUTOMATION_DIR="$PWD/packages"
cargo build --locked --bin universal
target/debug/universal plan examples/polyglot "$GRAPHEME_AUTOMATION_DIR"
```

Start a compatible Grapheme language server with that absolute environment
setting (restart it after changing catalogs). Check that `go_test(verbose: "yes")`
produces a Bool diagnostic in `.samsara/ci.gr`; `verbose: true` should clear it.
The CLI takes the directory explicitly. See [the fixture](../examples/polyglot/README.md)
for worker execution.

| Operation | Typed arguments | Worker command at repository root |
| --- | --- | --- |
| `rust_test` | `locked`, `offline` | `cargo test` with optional `--locked`, `--offline` |
| `python_test` | required `framework: "unittest"`, `discover` | `python3 -m unittest` with optional `discover` |
| `node_test` | `tap` | `node --test` with optional `--test-reporter=tap` |
| `go_test` | `verbose` | `go test` with optional `-v`, then `./...` |
| `zig_test` | required `root` enum | `zig test` followed by `src/root.zig`, `src/main.zig` or `zig/root.zig` |

All optional parameters are Booleans defaulting to false. No arbitrary paths,
flags or shell text are accepted. Tool names are capabilities, not install
requests. Python is the unmodified [vendored Grapheme package](../vendor/automation/PROVENANCE.md);
Node extends its counterpart with optional TAP output. Do not concatenate catalogs
with duplicate package IDs or operation names.

When changing a package, review the argv bindings, bump its exact `x.y.z`
version, and update the matching `catalog.json` pin with that version and the
lowercase SHA-256 of the **raw file bytes** (including its newline), e.g.
`shasum -a 256 packages/zig.json`. Keep `sdk: 1` on both. A digest checks
consistency, not publisher identity: review and protect both catalog and packages.
