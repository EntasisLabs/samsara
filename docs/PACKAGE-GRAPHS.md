# Package graphs on the native worker

Use the same `graph-submit`, job queue, dependency graph and evidence commands as the
[legacy graph tutorial](FIRST-RUN.md). The registry selects the workflow
contract; the repository cannot opt itself into a package or a tool.

## Operator state

Use a private `CI_STATE` outside Git on the coordinator and each worker.
Keep the registry, inventory, catalog and package files operator-owned,
regular, single-link, not writable by group or others, and at most 1 MiB each.
Use a real `packages` directory. Trust the filesystem, tools, package authors,
Git metadata and repositories: executing tests runs repository code. Neither
argv binding nor the local transport is a sandbox.

* `registry.json` is an array of approvals, for example
  `[{"id":"app","root":"/srv/app","commit":"<full lowercase Git OID>","workflow":".samsara/ci.gr","checks":["suite/verify"]}]`.
  Use the local clone root on each host. Each grant names an exact
  `package/operation`, not an executable or an unqualified operation.
* `packages/catalog.json` is the SDK 1 lock with `packages` entries containing
  `id`, `version` and lowercase `sha256` of the exact `<id>.json` bytes.
  For example, `suite.json` could contain
  `{"sdk":1,"id":"suite","version":"1.0.0","operations":[{"name":"verify","tool":"echo","parameters":[],"args":["checked"]}]}`.
  Review all tools and arguments before pinning. Do not authorize shell or
  arbitrary command interpreters. Operation names are unique across the lock.
* `workers.json` maps fleet aliases to slots. Example for a Linux host:
  `{"alpha":{"os":"linux","arch":"x86_64","idle":true,"tools":{"echo":{"path":"/usr/bin/echo","sha256":"<lowercase SHA-256 of executable>"}}}}`.
  Use Rust OS and architecture names and absolute paths on the named host.
  `idle` is operator eligibility; live reservations are tracked separately.
  Provision the **same bytes** for inventory, lock and packages across hosts.
  A change requires a new submission. The coordinator routes on declared
  capabilities; agents verify their platform and actual tools independently.
  A stale remote declaration can cause a disconnect after reservation.

## Run

Commit a workflow such as `pipeline CI { job "smoke" { step verify() } }`.
With the existing Linux service and forced-command SSH configuration:

```sh
export CI_STATE=/srv/ci-state
run=$(./ci graph-submit app "$oid" 1)
./ci graph-fleet coordinator alpha
./ci graph-status "$run"
./ci graph-log "$run" smoke 1 verify
./ci graph-result "$run" smoke 1 verify
```

For a single systemd worker use `graph-work alpha`. For a trusted local
smoke test use `graph-local coordinator alpha` **instead** of `graph-fleet`.
It starts separate native agents using the same lease protocol, without SSH
or systemd containment. Use a dedicated package queue/state: local agents
reject legacy graphs. Each consumer polls once. Inspect status for the
outcome. A job needs one slot offering all its tools. Jobs may use `needs`,
`when` and `max_attempts`; limits are 64 jobs, 64 steps per job, 10 attempts
and four concurrent slots. The report uses the operation name (`verify`),
adding the one-based step position on repeats (`verify-2`). The submission's
`plan.ir.steps` retains package, version, digest, logical tool and argv.

The worker launches the pinned executable directly with SDK-provided argv.
It clears the inherited environment and supplies an attempt HOME and TMPDIR,
plus the tool directory, `/usr/bin` and `/bin` on PATH. Provision real
executables and required helper tools accordingly. There is no workflow
shell, language switch or implicit Rust toolchain probe on this path.

## Compatibility and tests

Bare `fmt`, `clippy`, `test` grants retain the old grammar, IDs, wire format
and offline Cargo environment. Their argv and the fixed profile aliases now
come from the embedded SDK package `src/compat.json`. Do not mix bare and
qualified grants in one approval. To migrate, replace `check` clauses with
SDK `step` calls, pin the package and inventory, and change the registry
approval and commit together. No engine change is needed for a new package.

Run `cargo build --locked --bin native` then `python3 tests/test_package_fleet.py -v`
with a temporary directory outside Git. The suite uses disposable state,
real worker processes, command-line tools and a killed coordinator. The
legacy `python3 linux/fleet-verify` exercises local Cargo agents and faults.
