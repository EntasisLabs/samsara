# RFC0: prebuilt universal execution proof (Unix)

From the checkout root, with cached Cargo dependencies, Python 3.9+ and Node
20+ on PATH. Go is optional; use a real installed Go toolchain to exercise
its execution branch. Do not use optimized Python (the demo uses assertions).

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_TARGET_DIR="$PWD/target"
cargo build --locked --offline --bin universal --bin samsara-worker
python3 proof/demo.py
```

The harness uses the prebuilt binaries only. It copies `source/` and the
operator catalog into separate directories under `target/rfc0-*`, injects
negative cases, checks exact deterministic plans, runs two independent jobs,
then freezes SHA-256 of both binaries and the grammar. Only **after** that it
tries a new workflow using `go_test()` (unknown), adds `go/go.json` and its
pin to the operator catalog, and verifies lowering, independent denial, and
waiting. If Go exists it also requires a real passing `TestFrozenWorker`.
The final hashes must equal the frozen hashes. No language dispatch in the host.
The harness is a trusted fixture operator: it grants specific operations and
pins the plan and binaries for these known tests. Never auto-approve unreviewed
workflows, programs or catalog data this way.

## Host interface

```
target/debug/universal plan SOURCE CATALOG_DIR > PLAN
target/debug/universal run SOURCE PLAN OPERATOR_POLICY NEW_RUN_DIR
```

`SOURCE` is a small, quiescent, pre-staged tree of regular files and directories
(no symlinks or special files), with one `.samsara/ci.gr`, no TOML. Use the
shared fixture as the authoring example. The CLI doesn't fetch or infer source
from a branch. It pins the tree (relative UTF-8 paths, executable flag and
contents), workflow and raw catalog, resolves version and digest pins, parses
Grapheme Call slots and lowers only validated operations. Planning invokes no
job tools. The compact JSON bytes **including the final newline** are the plan
identity. Workers never resolve catalogs or recompile. Keep plan, policy,
immutable tools, catalog and new run directory outside the stage. Host paths
and binary arguments belong to the trusted operator, not the project.

For editor parity point Grapheme LSP's `GRAPHEME_AUTOMATION_DIR` to the same
absolute catalog directory (see `vendor/automation/PROVENANCE.md`). SDK 1's
shared authoring subset uses only flat operation names registered in the
pinned catalog, e.g. `step python_test(framework: "unittest", discover: true)`.
Both the planner and Grapheme LSP at `28a8609` reject imports (including
named imports), extra declarations, empty pipelines, jobs without work,
and mixing `step` with legacy `check` anywhere in a pipeline. The editor
also recognizes legacy check-only pipelines and `rustci`; these belong to
the native planner, not `universal`. DAG validation and worker admission
remain host responsibilities.

Operator JSON shape (placeholders; see `demo.py` for generation):

```json
{
  "plan_sha256": "<approved plan digest>",
  "allow": ["node/node_test"],
  "workers": {
    "slot2": {"idle": true, "os": "macos", "arch": "aarch64",
              "tools": {"node": {"path": "/absolute/node", "sha256": "<binary digest>"}}}
  }
}
```

Both processes check the exact plan and source plus explicit operation grants.
The worker checks the coordinator's policy digest and the copied tree. A slot
must match the local platform, idle state and **all** logical tools with
operator-pinned executable digests. No shell interpolation, PATH lookup, Cargo
configuration or Rust identity probing. The attempt gets its own source copy,
HOME and TMPDIR, PATH=/dev/null, null stdin and a 120-second process-group
timeout per step. Logs are inherited; final snapshot is the last stdout line.
Exit 3 means no compatible slot: no attempt for waiting jobs. Exit 1 means
failure/rejection. Retries within a run use the same plan and a fresh copy.

## Scope and results

This is a trusted native proof, not isolation. Tests run with host user and
network privileges. Protect stage, catalog, policy, tools, their dependencies
and all parent directories against concurrent changes. No remote transport,
worker authentication, dynamic inventory refresh, parallel slots, persistent
resume, cache, network enforcement or daemon containment. Each invocation is
a new run, not a resume after waiting. It reuses the existing DAG, including
gates and retry budgets; legacy Rust profiles/fleet are separate and unchanged.

`evidence.txt` is the demo transcript (local artifact path omitted) on Darwin
arm64, Python 3.14.6 and Node v24.12.0. Both tests ran with Rust unavailable
via PATH, on two local process slots on a build host that itself has Rust.
Go was not installed: planning/admission/waiting verified, execution skipped.
Binary digests are local evidence, not reproducible-build promises.

`cargo fmt --all --check`, `cargo clippy --locked --offline --bin universal
--bin samsara-worker -- -D warnings`, and `cargo test --locked --offline --lib
--bins --test cli --test contracts --test dag --test storage --test universal`
passed (61 passed, 3 ignored). The earlier full-suite run additionally reached
`tests/onboarding.rs`: 1 passed, 3 failed with `registry inside Git checkout`
because the checkout-only constraint required TMPDIR under this worktree.
Those existing tests require a temporary registry outside Git. The production
registry check was not weakened.
