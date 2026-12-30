# Asset Production Pipelines

Samsara supports general-purpose declarative pipelines alongside software CI. The same DAG scheduler, operator-pinned package catalog, worker routing, and content-addressed artifact store can drive asset production workflows such as `rndr-script` scene validation, binary export, headless GPU rendering, automated budget checks, and human visual review gates.

## Pipeline primitives

### 1. Typed package parameters & worker traits

Packages in `packages/` can declare constrained parameter types in addition to `bool` and `enum`:

- `int`: bounded integer (`min`, `max`, optional `default`)
- `relpath`: traversal-safe relative path (rejects `..`, leading `/`, NUL/whitespace, and optionally enforces `extensions`)
- `ident`: lowercase identifier matching `[a-z][a-z0-9_]*`

Operations may declare `requires_traits` (for example `["gpu"]`). Workers declare their capabilities in `workers.json` under `traits`, and Samsara schedules each job only onto workers that have both the pinned tools and all required traits.

Built-in asset packages:

- `packages/rndr.json` (`rndr_check`, `rndr_build`, `rndr_render` requiring `gpu`)
- `packages/asset_validate.json` (`asset_validate` backed by `samsara-asset-validate`)

### 2. Declared binary artifacts (`produces` / `consumes`)

Jobs can declare workspace-relative outputs with `produces "<relpath>"` and upstream inputs with `consumes "<relpath>"`.

- The planner verifies every consumed path is produced by an ancestor job in the DAG.
- After a job succeeds, the runner publishes declared outputs to the content-addressed `Store` with SHA-256 verification and media types (`.glb`, `.png`, `.json`, etc.).
- Before a downstream job runs, the runner stages its declared `consumes` artifacts into the job's working directory.
- Operators can fetch any published artifact with:

```bash
native graph-artifact <RUN_ID> <JOB_ID> <ATTEMPT> <REL_PATH>
```

### 3. Human review gates (`review visual` / `review manual`)

Any job may declare `review visual` or `review manual` (with or without executable steps).

- When a review-gated job completes its steps (or immediately for a review-only gate job), the DAG transitions it to `AwaitingReview` and pauses downstream jobs without holding a worker slot.
- Inspect the rendered previews and validation report with the script-free visual review dashboard:

```bash
native graph-status <RUN_ID> > status.json
python3 dashboard/review.py status.json --workdir . --native-bin target/debug/native --out review.html
```

- Settle the gate via CLI:

```bash
native graph-review <RUN_ID> visual_review approve --reviewer artist1
# or:
native graph-review <RUN_ID> visual_review reject --reviewer artist1 --note "lighting clipped"
```

Approval unblocks downstream jobs (e.g. `publish`); rejection marks the gate `Failed` and skips downstream `on success` jobs.

## Example

See `examples/asset-pipeline/pipeline.gr` and `examples/asset-pipeline/workers.json`, exercised end-to-end by `tests/test_asset_pipeline.py`.
