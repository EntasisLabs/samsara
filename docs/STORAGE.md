# Local CI storage (Unix)

## Native graph runs

`graph-work` creates a private `graph-store` under the **same CI_STATE as
jobs.db**. Keep them together; never reset the run ID sequence over old
records. Use a private state directory outside Git and a consistent worker
toolchain. Only approved, trusted, secret-free jobs: this is not a sandbox,
logs are not redacted, and same-user code can access state. This integration
does not apply to the legacy single-job runner.

```sh
./ci graph-status "$run"
./ci graph-log "$run" gate 1 clippy >check.log
./ci graph-result "$run" gate 1 clippy >check.json
```

The selector is run ID, job ID, **DAG attempt number**, check. Redirect raw
bytes rather than displaying untrusted terminal sequences. Reads require a
current registry pin, matching plan and clean verified source. They select
only checkpointed `progress.history[].steps[]`, check the expected identity
`v1/RUN/JOB/NATIVE_ATTEMPT/{log,result}/DAG_ATTEMPT-CHECK` and verify the
entire record before writing stdout. No path or caller-provided reference is
accepted. Missing, evicted, corrupt or unauthorized evidence fails closed.
Status retains legacy `dir` and `log` for local operators; these are **not**
retrieval authorities. Older steps and unfinished work may lack `log_ref`,
`result_ref` and `cache`. Never infer success from the presence of a record.

The worker drains combined stdout/stderr via a nonblocking pipe. It writes
at most 16 MiB per compatibility file (excess fails the step as `LogLimit`)
and holds only the first 1 MiB plus a truncation witness for Store. Each
completed check publishes that prefix and a versioned JSON result including
identity, exit, elapsed time, state and log reference. Artifact writes are
required before the grant-checked progress update. Stale or cancelled workers
cannot commit references; interrupted work is not reconstructed from disk.
A crash between writes and checkpoint may leave unreferenced records until
eviction. Artifact quotas: 4096 entries, 256 MiB total, 1 MiB per record;
cache: 512 entries, 4 MiB total, 4 KiB per record. Workspaces, compatibility
logs and SQLite need separate retention and disk limits.

With `graph-fleet`, only the coordinator publishes logs and results. A trusted
agent returns at most 1 MiB plus one truncation byte per completed check, not
a path or a Store reference. The coordinator validates the session fence,
sequence and expected check, writes a compatibility copy of the prefix only,
and checkpoints references through the queue. Cache keys also separate worker
aliases and include the agent's environment fingerprint. Use matching engine
versions on both ends; an agent's report is trusted, not independently attested.

Run `TMPDIR=/tmp python3 linux/fleet-verify` for local subprocess checks and
one- versus two-worker wall times. These include setup and synthetic delays;
they measure local concurrency, not network throughput or physical host loss.

`cache` is `hit`, `miss` or `error` for an inert observed-input marker,
consulted **after** execution, even on failed checks. It never restores a
target, skips a check or supplies a verdict. Key inputs include repository,
trusted policy version/root/workflow/approved checks, worker OS/arch and
rustc/Cargo verbose versions, optional worker `CI_IMAGE_REVISION`, verified
commit (including tracked lockfile), graph, job/check, fixed build settings,
RUSTFLAGS, CARGO_BUILD_TARGET and ordered argv. It is not a hermetic build
fingerprint: ambient tools, config and job-specific overrides may differ.

To exercise real local Git, workflow compilation, SQLite and Cargo recovery and retrieval with
an isolated test worker (no systemd), from the checkout root:

```sh
export TMPDIR="$(mktemp -d /tmp/graph.XXXXXX)" CARGO_NET_OFFLINE=true
cargo build --offline --locked --bin native
cargo test --offline --locked --bin native --no-run --message-format=json >"$TMPDIR/build.jsonl"
export GRAPH_HARNESS=$(python3 -c 'import json,sys; print(next(x["executable"] for x in map(json.loads,sys.stdin) if x.get("executable") and x["target"]["name"]=="native"))' <"$TMPDIR/build.jsonl")
linux/graph-verify --local
```

## Library API

`rust_ci_engine::storage` is a synchronous library.
Use a dedicated existing mode-0700 directory outside checkouts, owned by the
service user. Give `Store::open` its absolute physical path (no symlinks or
`..`), an artifact `Quota` and a separate cache `Quota`. Use consistent quotas
across all handles. Example inside a function returning `std::io::Result<()>`:

```rust
use rust_ci_engine::storage::{Attempt, Quota, Store};
let q = Quota { max_entries: 512, max_payload: 1 << 20, max_bytes: 64 << 20 };
let store = Store::open(root, q, Quota { max_entries: 32, ..q })?;
let id = Attempt { run_id: "run-42", job_id: "native", attempt: 2 };
let log = store.put_log(id, "lint.stderr", stderr_bytes, remaining_step_bytes)?;
let result = store.put_result(id, "lint.json", result_bytes)?;
assert_eq!(store.read_result(&result)?, result_bytes);
let retained = store.read_log(&log)?;
```

- Use globally unique run IDs within a store, positive native attempts, and
  unique names per step/stream. Run, job and name are single 1–128 byte ASCII
  labels (letters, digits, `_-.`, except `.` and `..`). References are logical
  `v1/run/job/attempt/kind/name` keys, **not** filesystem paths. Persist the
  returned contract references with the authorized result; reads verify their
  SHA-256, length and log truncation. The runner must fence result commits via
  the queue, authorize reads, redact secrets and bound capture before calling.
  Subtract each log's retained bytes from the combined step allowance. Logs
  keep a prefix up to that remaining allowance and the payload cap. Results
  and cache values never truncate; an over-budget record is rejected.
- `CacheKey::new(repository, trust, toolchain, inputs_sha256, argv)` hashes a
  versioned sequence of length-prefixed fields. Use operator-controlled repo
  and trust IDs, exact toolchain/platform/image, lowercase SHA-256 covering all
  relevant source, lockfiles, config and environment, and exact ordered argv
  including program (1–256 arguments; fields at most 4096 bytes each).
  `cache_put(&key, bytes)` stores inert data; `cache_get(&key)` returns
  `Ok(Some(bytes))` only after verification. Never execute, unpack into a
  checkout, or treat cached bytes as a verdict. Always run the actual checks,
  including on hits and cache errors. Namespaces separate lookups, not access
  control or eviction budgets; use different roots/users for hostile tenants.

## Durability and limits

All operations pin the root descriptor and use an exclusive advisory directory
lock. Use a local filesystem supporting locking, atomic rename and directory
sync. Only cooperating storage processes may write here; keep jobs out of the
store. SHA-256 detects corruption, not forgery by a writer with filesystem
access. `rustix` provides safe descriptor-relative operations without following
links; filenames are fixed prefixes plus hashes. A record contains its key,
truncation byte, SHA-256 over key + flag + payload, and payload. Missing artifacts
return `NotFound`; corrupt artifacts fail closed. Corrupt cache records are
unlinked and become misses; filesystem/cleanup failures propagate.

A new publication syncs a private staging file, makes room, atomically renames
and syncs the directory. The next operation removes abandoned staging. Replaying
identical retained data and truncation is idempotent; conflicts return
`AlreadyExists` while retained. Retry an ambiguous sync failure with the same
input. Atomicity is per record, not across evictions or an entire run: a crash
may leave old records evicted before a replacement lands.

Each pool has 1–16,384 entries, 1 byte–64 MiB maximum payload and a positive
encoded-byte budget (payload + key length + 33 per record). New inserts scan
and evict oldest mtime first, filename breaking ties. Reads don't refresh age.
No TTL, active-run pinning or permanent replay ledger: size for concurrent runs
and archive separately if needed. Reserve space for one extra staged record,
filesystem overhead and caller buffers; enforce physical limits with OS quotas.

## Optional SurrealDB job store (experimental)

SQLite (`jobs.db`) remains the default. For a remote queue over WebSocket, save this JSON outside the checkout as `$HOME/.config/samsara/store.json`:

```json
{"endpoint":"ws://127.0.0.1:8000","namespace":"samsara","database":"lab"}
```

```sh
cargo build --locked --bin native --features surreal-ws
export SAMSARA_SURREAL_CONFIG="$HOME/.config/samsara/store.json"
```

Use the same settings for every submitter, coordinator, queue worker and status command. `./ci` passes the absolute config path to systemd workers, not fleet agents. Invalid configuration or connection failure does not select SQLite. Unset the variable to switch back; no jobs are migrated. Evidence and checkouts remain local.

`ws://` is unencrypted. Use loopback or an encrypted tunnel to a dedicated instance. For root authentication add an `auth` object with `username` and `password` strings; restrict the file to mode 0600. Same-user build code can read it, so never use shared or production credentials.

### Distributed benchmark: Linux and Windows via WSL

The [lab guide](../linux/LAB.md) shows how to run a fixed CPU workload against a shared queue and check each winning result against a local baseline. Start with 10 jobs before scaling to 100 or 1,000. The benchmark requires the opt-in `bench` patch in the guide.

In one lab series, **1,150 jobs produced 1,150 verified results**. The queue recovered after a worker was killed, the network tunnel disconnected and the test database restarted. One job needed a second attempt.

The largest batch took **12 minutes 20 seconds** including verification. Linux finished 988 jobs and WSL finished 12. This demonstrates recovery, not balanced scheduling or a speedup over one host. The tests did not cover overnight operation or host reboots.
