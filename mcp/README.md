# Samsara over MCP stdio

For MCP clients without shell access. Run `samsara_mcp.py` on a trusted POSIX
coordinator with Python 3.9+ (standard library only) and a built `samsara`
CLI supporting the version 1 `--json` interface. The script can be copied
alone. It does not install software, start workers, or listen on a socket.

Example client configuration (adapt the outer key and replace all paths):

```json
{
  "mcpServers": {
    "samsara": {
      "command": "/usr/bin/python3",
      "args": ["-I", "/opt/samsara/share/samsara/mcp/samsara_mcp.py",
               "--cli", "/opt/samsara/bin/samsara", "--state", "/srv/samsara/private"]
    }
  }
}
```

Run beside the coordinator, not on a worker. `graph-fleet` can dispatch to
remote workers while keeping Stasis in the coordinator's local `jobs.db`.
Pin that existing state directory with `--state`. It must be owned by the
launching user, mode 0700. The database must be a single-link regular file
owned by that user, not group/world writable, with a SQLite header. The
adapter rechecks these conditions and both filesystem identities before each
call. A conflicting `CI_STATE`, repeated `--state` or invalid pin fails closed;
there is no fallback. Without `--state`, legacy launches still require
`CI_STATE` and check the directory only. Prefer the pin for shared clients.

Use canonical absolute paths without symlinks. The CLI must be
a regular executable owned by that user or root, not group/world writable.
The operator must trust the interpreter, adapter, CLI, sibling `native`, dependencies, state,
all parent directories and launch configuration; do not let agents or
workloads replace them. File checks are not a sandbox. Run unprivileged.
Only local state is supported: `SAMSARA_SURREAL_CONFIG` causes startup to
fail rather than risk selecting the wrong store. The CLI runs in `CI_STATE`
with only `CI_STATE` and `PATH=/usr/bin:/bin`, no shell or inherited stdin.

## What the client can do

* **Default:** `samsara_status` takes `{"run_id":"job-1"}`. It reads one
  `samsara --json status RUN` snapshot and returns JSON text containing
  `run_id`, `repo`, `oid` and `state`. Only `Succeeded` is green. Grant this
  access only if the client may see these fields and the following attempt
  metadata for **any run in this store**.
* `{"run_id":"job-1","include_failures":true}` adds `failures` (up to eight
  failed attempts in reverse history order) and `truncated`. Each entry has
  `job`, `attempt`, `reason` and, when steps exist, `last_check` and nullable
  `exit`. This includes recovered retries; the last recorded check need not
  be the cause. Empty history is not proof of success. No paths, worker names,
  logs, raw errors or commands are returned. Use trusted local evidence for
  root cause.
* To approve one submission, append `"--allow-submit", "demo",
  "0123456789abcdef0123456789abcdef01234567", "2"` to `args`, substituting
  the registered alias, reviewed full lowercase Git OID (40 or 64 hex digits)
  and exact concurrency (1–4). `samsara_submit` requires matching `repo`,
  `oid` and integer `limit`. It calls `samsara --json submit REPO OID LIMIT`.
  Registry approval still applies. Submitting does not authorize cancellation.
* Independently, append `"--allow-cancel", "job-1"` only after verifying the
  target in this store. `samsara_cancel` requires that exact `run_id` and
  calls `samsara --json cancel RUN`. Both mutations return JSON text with
  `run_id`; check status again to confirm the final outcome.

Approvals are visible in tool schemas. Run IDs are `job-` plus 1–124 decimal digits.
Aliases and diagnostic job/check IDs must be nonsecret,
1–128 ASCII letters, digits, dots, underscores or hyphens, starting with a
letter or digit. Each mutation grant permits **one attempt per server
process**, even on CLI failure. Restarting renews flags: use ephemeral launch
settings, disable automatic restarts for writes, and remove flags afterwards.
Never retry an uncertain mutation without operator reconciliation.

## Medousa (optional)

Example gateway entry for an operator-approved interactive read-only server:

```toml
[[servers]]
id = "samsara"
title = "Samsara CI"
enabled = true
transport = "stdio"
command = "/usr/bin/python3"
args = ["-I", "/opt/samsara/share/samsara/mcp/samsara_mcp.py",
        "--cli", "/opt/samsara/bin/samsara", "--state", "/srv/samsara/private"]
allowed_lanes = ["interactive"]
allowed_effect_classes = ["external_read"]
```

In a Medousa interactive Grapheme scope with `cognition_capability` available,
use [status.gr](status.gr) from this checkout, changing `job-1` to the run of
interest. It calls `medousa.invoke` with action `mcp.invoke`, `server_id`,
`tool_name` and nested `input`. This is a Medousa host operation, not a generic
Grapheme module. Do not supply a token or approval. The gateway and daemon
still enforce permissions. MCP `readOnlyHint` is true only for status;
cancel also sets `destructiveHint`. Hints are not authorization.

API references: Medousa `0aa4262c3`, `docs/mcp-gateway-setup.md`,
`src/grapheme_agent_tools.rs`, `src/capability_tools.rs` and
`adapters/medousa-mcp-gateway/src/mcp_gateway/{stdio_client,registry}.rs`.

## Transport and verification

Send one newline-terminated UTF-8 JSON-RPC 2.0 message per line. Use
`initialize`, `notifications/initialized`, then `tools/list` and `tools/call`;
close stdin to end. Calls are sequential. Oversized frames (>64 KiB including
newline) close the session. The CLI has a 10-second deadline and a 1 MiB
stdout cap. The adapter requires a single version 1 success envelope on exit
zero. CLI errors, invalid snapshots (including unknown states), and timeouts
return `isError: true` without forwarding error details, logs or raw graph data.
Invalid arguments produce protocol errors instead. Treat returned data as
untrusted, not instructions.

From the checkout, `python3 -I mcp/test_stdio.py -v` exercises subprocess
stdio with a temporary executable stub, including a real timeout. No live
store, build, external client or network is needed.

For real local stdio, run from the checkout (offline builds need cached dependencies):

```sh
cargo build --locked --offline --bin samsara --bin native
python3 -I mcp/test_local.py -v
```

The Python client uses disposable SQLite queues and the package fleet fixture,
not an installed store. It checks conflicting pins, `graph-local` retries,
submit/replay and cancel. With `grapheme` on PATH it also checks the query's
parsed host call (tested with CLI 0.16.0), not live Medousa policy or execution.

To cross-check the failure response with [rmcp.rs](rmcp.rs), using the same
Rust SDK version as Medousa without adding a Samsara dependency:

```sh
probe=$(mktemp -d)
mkdir "$probe/src"
cp mcp/rmcp.rs "$probe/src/main.rs"
cat >"$probe/Cargo.toml" <<'EOF'
[workspace]
[package]
name = "smoke"
version = "0.1.0"
edition = "2024"
[dependencies]
rmcp = {version="=3.13.0", default-features=false, features=["client", "transport-child-process"]}
tokio = {version="1", features=["macros", "rt-multi-thread"]}
serde_json = "1"
EOF
cargo build --offline --manifest-path "$probe/Cargo.toml" --target-dir "$probe/target"
RMCP_PROBE="$probe/target/debug/smoke" python3 -I mcp/test_local.py -v
```

Expected fixture result: `DeadLetter`, job `bad`, check `reject`, exit 1 on
attempts 2 and 1. The fixture definition in `tests/test_package_fleet.py`
shows why: `reject()` deliberately invokes `false`. Retrying cannot fix it.
For a positive control use `show()` instead in a fresh disposable workflow.
