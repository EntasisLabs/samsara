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
      "args": ["-I", "/opt/samsara/mcp/samsara_mcp.py", "--cli", "/opt/samsara/samsara"],
      "env": {"CI_STATE": "/srv/samsara/private"}
    }
  }
}
```

Use canonical absolute paths without symlinks. `CI_STATE` must already be a
configured directory owned by the launching user, mode 0700. The CLI must be
a regular executable owned by that user or root, not group/world writable.
The operator must trust the interpreter, adapter, CLI, dependencies, state,
all parent directories and launch configuration; do not let agents or
workloads replace them. File checks are not a sandbox. Run unprivileged.
Only local state is supported: `SAMSARA_SURREAL_CONFIG` causes startup to
fail rather than risk selecting the wrong store. The CLI runs in `CI_STATE`
with only `CI_STATE` and `PATH=/usr/bin:/bin`, no shell or inherited stdin.

## What the client can do

* **Default:** `samsara_status` takes `{"run_id":"job-1"}`. It reads one
  `samsara --json status RUN` snapshot and returns JSON text containing
  `run_id`, `repo`, `oid` and `state`. Only `Succeeded` is green. Grant this
  access only if the client may see these fields for **any run in this store**.
* To approve one submission, append `"--allow-submit", "demo",
  "0123456789abcdef0123456789abcdef01234567", "2"` to `args`, substituting
  the registered alias, reviewed full lowercase Git OID (40 or 64 hex digits)
  and exact concurrency (1–64). `samsara_submit` requires matching `repo`,
  `oid` and integer `limit`. It calls `samsara --json submit REPO OID LIMIT`.
  Registry approval still applies. Submitting does not authorize cancellation.
* Independently, append `"--allow-cancel", "job-1"` only after verifying the
  target in this store. `samsara_cancel` requires that exact `run_id` and
  calls `samsara --json cancel RUN`. Both mutations return JSON text with
  `run_id`; check status again to confirm the final outcome.

Approvals are visible in tool schemas. IDs and aliases must be nonsecret,
1–128 ASCII letters, digits, dots, underscores or hyphens, starting with a
letter or digit. Each mutation grant permits **one attempt per server
process**, even on CLI failure. Restarting renews flags: use ephemeral launch
settings, disable automatic restarts for writes, and remove flags afterwards.
Never retry an uncertain mutation without operator reconciliation.

## Transport and verification

Send one newline-terminated UTF-8 JSON-RPC 2.0 message per line. Use
`initialize`, `notifications/initialized`, then `tools/list` and `tools/call`;
close stdin to end. Calls are sequential. Oversized frames (>64 KiB including
newline) close the session. The CLI has a 10-second deadline and a 1 MiB
stdout cap. The adapter requires a single version 1 success envelope on exit
zero. CLI errors, invalid snapshots (including unknown states), and timeouts
return `isError: true` without forwarding diagnostics, logs or raw graph data.
Invalid arguments produce protocol errors instead. Treat returned data as
untrusted, not instructions.

From the checkout, `python3 -I mcp/test_stdio.py -v` exercises subprocess
stdio with a temporary executable stub, including a real timeout. No live
store, build, external client or network is needed.
