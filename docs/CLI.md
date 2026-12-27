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

## Quickstart: inspect CI from an agent

**No shell access needed.** MCP clients can use the same
[stdio adapter](../mcp/README.md). On the trusted coordinator, [install the matching
pair](INSTALL.md) with `--with-mcp` or extract the private archive. Configure
the client's `samsara` server to launch this command with separate arguments:

```sh
python3 -I "$prefix/share/samsara/mcp/samsara_mcp.py" \
  --cli "$prefix/bin/samsara" --state "$CI_STATE"
```

Use canonical absolute paths and an existing private (0700) coordinator directory
containing `jobs.db`. Keep SQLite local even when workers are remote. Do not set
`SAMSARA_SURREAL_CONFIG`. Only connect clients trusted to inspect any run there.

Call `samsara_status` with `{"run_id":"job-1","include_failures":true}` (replace
`job-1` with a real ID). Only `Succeeded` is green. The last check and exit code
help locate a failure, not prove its cause. Submit and cancel each require separate,
one-attempt approvals. For Medousa see the [Grapheme query](../mcp/status.gr);
registration and gateway policy are operator responsibilities.

**No existing store?** [Run the integration test](VERIFICATION.md#shared-mcp-and-dogfood)
to see a failed Cargo test and a corrected run through MCP, without fleet access.
Or follow [First graph](FIRST-RUN.md) to configure a coordinator.

### Shell alternative: portable skill or [JSON CLI](CLI.md)

[**samsara-ci**](../skills/samsara-ci/SKILL.md) is a portable Agent Skill. From a trusted Samsara checkout, copy the whole folder into your client's skill directory (example for clients that scan `.agents/skills`):

```bash
mkdir -p "$HOME/.agents/skills"
cp -R -i skills/samsara-ci "$HOME/.agents/skills/"
```

Reload skills in your client. For a shell agent without skill discovery, point it directly at `skills/samsara-ci/SKILL.md`. Try a saved failure offline with Python 3.11+:

```bash
python3 -I skills/samsara-ci/scripts/summary.py < dashboard/samples/job-3.json
```

For live use, [install the matching pair](INSTALL.md) and [configure the coordinator](FIRST-RUN.md). Put the trusted prefix’s `bin` first on `PATH` and set `CI_STATE` to the operator-provided absolute private state directory. `SAMSARA_HOME` is for checkout fallback. Only grant shell access to trusted agents: the skill is guidance, not an access boundary.
