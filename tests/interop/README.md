# Installed CLI acceptance (POSIX, Python 3.9+, system Git)

Copy this directory anywhere. No checkout, skill, SDK, daemon or build is
needed. Use a **trusted installed executable that honors `CI_STATE` and uses
local storage by default**, on an offline test host. This is environment
isolation, not a sandbox for untrusted binaries. Never point it at a fleet.

```sh
python3 -I tests/interop/selftest.py                      # simulation only
python3 -I tests/interop/accept.py /absolute/bin/samsara  # scripted CLI
python3 -I tests/interop/accept.py --relay /absolute/bin/samsara
```

Each probe creates a private temporary home, state, empty client cwd and
separate local Git repo. Only the generated commit and one `fmt` job are
approved. The probe passes a fresh environment (no inherited coordinator,
credentials or Git config), never starts workers and removes the tree on
normal exit or exceptions. Every command uses a new CLI process. Expect
exit 0 **and** a final `contract: pass` JSON record. Save stdout privately
as JSONL; it includes paths, argv, exit codes and decoded replies. Do not
publish raw snapshots. Observer calls independently re-read the pinned
Enqueued and Canceled graph and repeat the malformed submission; verification
uses the public CLI, not database access or participant claims.

## Evidence levels

- `selftest.py` uses a fake executable and scripted relay input. It tests the
  verifier, not the product. Scripted acceptance against an actual installation
  proves only CLI behavior.
- `--relay` waits for five commands on stdin. For a separately authorized
  independent trial give the participant only `TASK.md`, opening fixture
  fields and subsequent **client** results. Forward each command verbatim;
  unexpected argv aborts without execution. No shell or agent is launched.
  A human or simulated relay is a rehearsal, not external-agent evidence.
- For a real mediated trial retain UTC time, installed build identifier,
  independent agent name/version, original session transcript including final
  report, and matching JSONL. Compare all requested report fields to client
  and observer records. Record discrepancies as failures. Only a reviewed
  matching transcript with provenance supports that specific agent trial;
  the harness cannot attest who sent input (`external_agent_verified: false`).
  This does not establish autonomous skill discovery or worker execution.
