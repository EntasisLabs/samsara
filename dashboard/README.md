# Samsara · offline run history

This dashboard renders graph history, not a live queue. When reading a stopped database, `demo` uses a private SQLite copy even if `SAMSARA_SURREAL_CONFIG` is set. For distributed benchmark results, check `verified.json` as described in the [lab guide](../linux/LAB.md).

From the repo root, Python 3.11+ standard library, POSIX shell, no server:

```sh
out=$(mktemp -d)
dashboard/demo > "$out/history.html"
python3 -B dashboard/test_dashboard.py -v
```

Open `history.html` locally. Expand runs to compare them. Each column is a dependency
level, **not** a time slice. Select a name for attempts or follow its prerequisite
links back through the DAG. The three `samples/` files are reduced `./ci graph-status`
exports of local `linux/graph-verify` runs. Source, IR, commands,
paths and private diagnostics were removed and log locations replaced with markers.

* job-3: `bad` exits 101 twice, `blocked` skips; `diagnose` and `audit` succeed.
* job-1: `slow` moves from `g64225-old` to `g64225-new15` on retry. The graph
  succeeds despite the retained lease expiry. The native span is about 38.33 s.
* job-2: cancellation leaves `waiting` unstarted and no native timestamps.

## Replay a stopped database

Use a stopped, checkpointed state directory with `jobs.db` and no WAL or journal.
Keep raw snapshots private: logs and paths can contain sensitive data.
Replace the absolute path and run IDs below with yours.

```sh
cargo build --locked --offline --bin native
dashboard/demo /absolute/path/to/state job-1 job-2 job-3 > "$out/replay.html"
```

The native CLI can initialize SQLite even for status. The demo runs only
`./ci graph-status ID` against a **temporary copy** of `jobs.db` and deletes the
copy and exports on exit. Use trusted local databases only. Do not use this copy
procedure on live state; obtain a consistent offline backup first. There is no
run discovery, mutation, polling or log access. The adapter itself doesn't run CI.

## Interpretation and privacy

* Span = earliest recorded native start to latest finish for terminal runs, not
  summed durations. Starts can repeat after takeover. Step milliseconds are last
  checkpoint values (possibly zero); a missing exit is not success.
* Step `log_ref` remains a boolean for any log location, including legacy
  workspace paths. `immutable_log_ref` and `result_ref` separately flag native
  reference objects with a nonempty URI or path. Only presence is reported;
  stored bytes may have been evicted or corrupted. `cache` is `hit`, `miss`,
  `error` or `null` (absent/unrecognized). Hits record prior observation of
  inputs, never a skipped check or cached verdict. Legacy samples have both
  immutable flags false and cache unreported.
* `artifacts` counts an
  explicit `artifacts` array at run, job attempt or step scope; absent/non-array
  means unreported (`null`), **not zero**. Native result references are separate from
  these arrays.
* Only selected fields are projected. Unknown error prose is withheld, labels
  restricted to short ASCII identifiers and some common credential prefixes
  rejected. Paths, argv, source and artifact bodies are never rendered. HTML uses
  escaped text, numeric fragment targets, no scripts and a restrictive CSP.
  Revision IDs, timestamps, repo, worker and job names remain visible. Never put
  secrets in identifiers; review before sharing. This isn't a general secret scanner.
