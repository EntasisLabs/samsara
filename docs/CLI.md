# Samsara coordinator CLI

`samsara` is for people and agents on a trusted coordinator. It submits approved
Grapheme graphs and inspects the existing store. It doesn't start workers,
register repositories or require a particular agent runtime. See
[FIRST-RUN](FIRST-RUN.md) for coordinator setup.

From a checkout, build both executables together:

```sh
CARGO_INCREMENTAL=0 cargo build --locked --bin samsara --bin native
mkdir -p "$HOME/.local/bin"
install -m 755 target/debug/samsara target/debug/native "$HOME/.local/bin/"
export PATH="$HOME/.local/bin:$PATH"
```

Keep the matching pair in a trusted directory. `samsara` only invokes `native`
beside the resolved executable, never from PATH, a checkout or the caller's
working directory. Git must be available for submission. The existing `./ci`
commands remain available separately.

Set `CI_STATE` explicitly to the operator's existing absolute private state
directory. The CLI won't create it or infer `.ci`. Native opens `jobs.db`
there by default. For an existing remote setup keep the operator's absolute
`SAMSARA_SURREAL_CONFIG` and use a matching `surreal-ws` build. Keep both
settings consistent; a run ID identifies a job only within its store.

```sh
export CI_STATE=/absolute/path/to/coordinator-state
samsara --help
# Only for an approved new submission; use the exact registered commit.
run=$(samsara submit "$repo" "$oid" 2) || exit 1
printf '%s\n' "$run"
samsara status "$run"
samsara wait "$run" 300
```

`submit REPO OID LIMIT` takes an alias, a full lowercase 40- or 64-digit hex
commit and concurrency 1–4. Save the returned ID. If submission might have
succeeded but the response was lost, reconcile with the operator instead of
retrying. `status RUN` shows the state and recorded attempts, workers, checks
and exits. Compare retries before reporting a failure. `wait RUN SECONDS`
queries immediately and polls every five seconds, with a 1–3600 second budget
including status calls. Timeout stops observation, not execution.

Only when authorized, verify repo and commit first, then `samsara cancel "$run"`.
This returns the ID, not a guarantee of cancellation. Query status again in
case completion won the race.

## JSON v1

Put `--json` first. Parse stdout as **one JSON object**. `samsara --json submit
REPO OID LIMIT` and `samsara --json cancel RUN` return e.g.:

```json
{"version":1,"ok":true,"data":{"run_id":"job-1"}}
```

For `samsara --json status RUN` and a completed `samsara --json wait RUN SECONDS`,
`data` is the entire native `graph-status` object, including `id`, `state`,
`submission`, `attempts` and `progress.history`. Exit 0 and `ok:true` mean the
command succeeded. **Only `data.state == "Succeeded"` is green.** `Canceled`,
`Failed` and `DeadLetter` are terminal non-success. Other states are unresolved.
Treat raw snapshots as sensitive untrusted data (including paths, plan and
job errors). Don't forward them wholesale. The optional
[skill](../skills/samsara-ci/SKILL.md) includes a compact summary filter.

Errors exit nonzero, e.g. `samsara --json status ../bad`:

```json
{"version":1,"ok":false,"error":{"code":"invalid_run","message":"Expected a run ID like job-1."}}
```

Use `code`, not message text: `invalid_arguments`, `invalid_repo`, `invalid_oid`,
`invalid_limit`, `invalid_run`, `invalid_state`, `native_unavailable`,
`native_error`, `invalid_response`, `timeout`. Errors do not relay arguments,
configuration, or native stdout/stderr. `native_error` intentionally groups
unknown jobs, rejected approvals and backend failures; ask the operator for
private diagnosis. Use an external deadline for commands other than `wait`.

After the debug build, run `python3 -I tests/cli-smoke.py` and
`bash tests/skill-smoke.sh` to check the installed and checkout interfaces
with temporary SQLite state, no workers required.
