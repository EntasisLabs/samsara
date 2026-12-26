# Samsara run history

Run from the Samsara root. The two isolated Cargo workspaces don't change the
main build or the Python dashboard. Neither Python nor Node is needed to build,
serve or view the reports. This reads saved files, **not** a database or cluster.

## Launch after building

```sh
target/history/history-server dashboard/samples/job-1.json dashboard/samples/job-2.json dashboard/samples/job-3.json
```

Open **http://127.0.0.1:8787/** (literal IPv4 address); stop with Ctrl-C. Replace
the arguments with 1–8 explicit `graph-status` JSON files in display order. Use
regular files in trusted directories. Replace a file by renaming a completed
copy over it. No restart, rebuild or page reload is required. Restart to change
the list. Each poll reads the files sequentially, not as a transaction.

The Rust binary embeds only the page, renderer and scripts. It serves exact GET
routes, checks Host, doesn't enable CORS, and has no filesystem browsing or write
API. **Loopback isn't authentication:** local clients can see display data. Do
not proxy or expose the service. Do not serve the checkout or `target` directory.

## Reading the console

The first Failed or DeadLetter run opens by default (otherwise the first file).
The headline reports the selected job’s latest result. Expand any attempts to
compare their workers, step exits and elapsed times in place. The latest
attempt opens by default. Returning to a run restores its selected job and
open attempts, provided their identifiers still match. Step times do not
measure the duration of the whole run.

Choose a job in the graph or switch to **List**. Needs and Feeds jump to
neighbors. The graph orders jobs by dependency depth, left to right on
desktop and top to bottom on phones. Several edges can share a route.
The inspector lists exact neighbors. An arrow shows a prerequisite and
cannot establish why a job ran or was skipped.

The run selector counts jobs by latest recorded state, distinguishing
explicit skips from jobs without attempts. Run outcomes come directly from
the export. “Last read” is the local time of the most recent successful
read of the saved files. A warning stays visible during failed updates.

## Build once

Tested with Rust 1.100.0, wasm-bindgen-cli 0.2.130 and the sibling checkout
`../entasis/grapheme-ui` at `5ecf68a288fd214281b37aaf6e99b238dce309bf`
(a path dependency, not pinned by the lockfile). Install missing tools only:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked --root "$PWD/target/history/tools"
WASM_BINDGEN=target/history/tools/bin/wasm-bindgen dashboard/grapheme/build --web
```

With the CLI on PATH, use `dashboard/grapheme/build --web`. This checkout also
has a matching executable: `WASM_BINDGEN=target/history/wasm-bindgen dashboard/grapheme/build --web`.
Build intermediates go to `target/history/runtime-cache` and `runtime-site`;
only `target/history/history-server` is needed at runtime.

## Runtime contract and limits

- Every two seconds the browser requests `/history.json` (no-store). It returns
  `{caption, cards: [{id, result, jobs}]}`. Each job has only its ID, direct
  `needs`, attempt `limit`, `skipped` flag and sorted `attempts`. Only
  attempt number/state, worker, step check, exit (null/missing = unavailable),
  elapsed milliseconds and skipped job IDs contribute to the display. All other
  details, including logs, commands, errors, paths, artifacts, credentials and
  native attempt payloads, are omitted. No references are followed.
- Input requires `id`, `state`, `submission.plan.jobs` (unique `id`, positive
  `max_attempts`, `needs` array), `progress.history` and `progress.skipped` as in the samples.
  Missing dependencies, duplicate edges and cycles reject the update.
  Limit 2 MiB per file, 1–64 planned jobs per run, 256 combined attempts/skips
  and 512 steps across files. Run IDs, attempt keys, checks per attempt and
  skips must be unique; attempts must be in plan and within budget. States are
  enumerated. Exits are signed 32-bit; elapsed times are nonnegative safe integers.
  Display identifiers are public: 1–64 ASCII letters, digits, `_`, `.` or `-`,
  starting with alphanumeric or `_`. Common token prefixes are rejected, but
  **never put secrets in labels**; arbitrary opaque identifiers can't be classified.
- Missing, malformed or invalid input rejects the whole update (empty 422).
  The browser warns and retains any last good view until recovery. Only changes
  to the displayed projection trigger a redraw.
- `history.gr` draws job surfaces, state colors and retry numbers through a
  typed `Refresh` mutation. The browser supplies SVG connectors and native
  buttons. Names and outcomes stay visible even if WebGPU fails. A fresh
  same-origin iframe owns each winit loop. The inert canvas uses physical
  pixels and scales back to match the logical button and edge coordinates.
  HTML handles startup, errors and graphs over 4096 physical pixels on either
  axis. Long job IDs are ellipsized in nodes and shown in full in the inspector.
  **Show HTML** switches the graph to its fallback renderer.

## Standalone HTML (separate, trusted fixtures only)

Use jq and `grapheme-ui` on PATH or the existing CLI build:

```sh
mkdir -p target/history
GRAPHEME_UI=../entasis/grapheme-ui/target/debug/grapheme-ui dashboard/grapheme/build target/history/runtime-static.html
```

Open the output directly. This preserves the previous static workflow: jq stamps
the reviewed `dashboard/samples/*.json` into a temporary copy of `offline.gr`. Don't
put untrusted exports there. The web build skips stamping entirely.

## Verification and local evidence

After both builds, with port 8787 free:

```sh
cargo test --locked --release -j 4 --manifest-path dashboard/grapheme/server/Cargo.toml --target-dir target/history/runtime-cache
(cd dashboard && python3 -B -m unittest test_dashboard)
node dashboard/grapheme/smoke.mjs ~/Library/Caches/ms-playwright/chromium_headless_shell-1255/*/chrome-headless-shell
```

The optional browser test uses Node 24 and a local Chromium headless shell
(substitute your executable). Software WebGPU flags are for this isolated test
only. It starts/stops the binary, uses a disposable input, checks asset routes,
MIME, POST rejection, sentinel redaction, duplicate IDs, markup and oversized
input. In each browser mode it replaces a file with truncated JSON, checks the
last-valid warning, then changes an audit node to `review` and the interrupted
worker to `REFRESHED-42` without navigating. It exercises Tab before any clicks,
focus after refresh, pointer and Enter selection, multiple open attempts,
the list view, skipped vs unattempted jobs, renderer switching, 2× mobile layout,
static export and served WASM SHA-256 before/after. Inspect the screenshots:

- `target/history/{rndr,html}-{before,retry}.png`: desktop failure and recovery stories.
- `target/history/{rndr,html}-{narrow,narrow-retry}.png`: 390px layouts.
- `target/history/{rndr,html}-{invalid,after}.png`: invalid input and recovery.
- `target/history/rndr-static.png`: standalone report via `file:`.

Expect **3 runs / 11 jobs / 10 attempts / 2 skipped jobs**: interrupted `slow`
reassigned from `g64225-old` to `g64225-new15`, `diagnose` skipped, job-2
canceled with two cancelled attempts, and job-3 DeadLetter with two `bad`
exits of 101.
