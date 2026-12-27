# Three frozen Rust graphs

This is preparation and acceptance tooling, **not fleet provisioning**. Use only
trusted sources, workers, toolchains, caches and operator paths. `--frozen`
constrains Cargo resolution, not build scripts or tests. No sandbox is implied.
The helper never launches SSH, installs grants or modifies an existing state.

`dogfood.py:PINS` is the input lock. The current selections and deterministic
workflow commits are:

| Source | Cargo scope | Overlay SHA-1 |
|---|---|---|
| `~/grapheme/grapheme` | compiler + artifact (`-p` each) | `e23571c7c00854ca16feae0df56fdf1727d32028` |
| `~/stasis/stasis` | `-p stasis-rs --features native` | `6c112aec1c4dcc70dc05e9641071ca6fc321d066` |
| `~/samsara` | default package | `deceb1bd5cf5dd9c6bc6ea8fb8ee7caafc7888d0` |

Stasis now uses `native` for the host features including GenAI and Surreal,
not the older [lab](../../docs/RFC-0002.md) `full`. These are not all-feature
workspace sweeps. Each snapshot is a new shallow Git repository fetched via
local file transport by full commit, never a worktree of the input. Dirty and
ignored source files are not copied. Only `dogfood.gr` is added. Keep bootstrap
binaries and build outputs outside the snapshot. Re-pin by reviewing and editing
`PINS`, checking Cargo selection and lock, then regenerating everywhere.

## Local proof (from Samsara checkout, no fleet)

Use Git, Python 3.9+, `/usr/bin/python3`, rustup, a native linker and a warm
Cargo cache. Keep temporary state outside Git. The fixture uses the debug
pair in `target/debug`, real Cargo and two `graph-local` agents. It queries
both runs via the read-only MCP adapter pinned to each disposable database. It tests a
failing assertion, a clean retry on a different pin, and rejection of wrong
placement and corrupt log bytes. `DOGFOOD_REAL=1` additionally prepares all
three real pins under `target`, checks frozen metadata for the host, submits to
three disposable local queues and inspects the compiled plans **without
executing those builds**. Omit the variable for just the fixture tests.

```sh
CARGO_INCREMENTAL=0 cargo build --frozen -j4 --bin native --bin samsara
DOGFOOD_REAL=1 python3 -B examples/dogfood/test_dogfood.py -v
```

## Prepare (operator, one fresh state per repo and attempt per host)

Use the same helper and matching package-capable native release on coordinator
and workers. In Bash on each host, from the helper checkout:

```bash
set -eu
umask 077
unset SAMSARA_SURREAL_CONFIG
D=$PWD/examples/dogfood/dogfood.py
base=$(mktemp -d "$HOME/dogfood.XXXXXXXX")  # outside Git, keep this path
printf 'Private staging: %s\n' "$base"
```

On each worker only, generate its tool once. `cache` must be a pre-populated,
credential-free, worker-only Cargo home, including locked Git dependencies.
Use trusted `/usr/bin` helpers. The package agent clears the environment;
the hashed launcher restores offline Cargo home, toolchain PATH and debug-off
settings, and checks the actual cargo/rustc hashes. Keep its absolute path.

```bash
cache=$HOME/dogfood-cargo
python3 "$D" worker "$base/tools" "$(rustup which cargo)" "$cache"
```

Operator: distribute **only** each reviewed `tools/slot.json` as
`$base/terra.json` and `$base/venus.json` respectively on all three hosts.
Don't substitute a local descriptor for a missing worker. Map `r2terra` to
Terra and `r2venus` to Venus in your existing authorized setup. For a purely
local smoke test instead, use the same local slot file for both arguments.

On each host, set `repo` to `grapheme`, `stasis` or `samsara`. Repeat for all
three. Optional `--source /absolute/local/clone` overrides lookup, **not** the
pin; `--snapshot /new/path` separates checkout from private state.

```bash
repo=grapheme
export CI_STATE="$base/$repo"
oid=$(python3 "$D" prepare "$repo" "$CI_STATE" "$base/terra.json" "$base/venus.json")
cat "$CI_STATE/manifest.json"
git -C "$CI_STATE/snapshot" show --stat "$oid"
```

Review the generated [package files and registry](../../docs/PACKAGE-GRAPHS.md).
Compare manifests across hosts: identical parent, overlay, catalog, package and
inventory hashes; registry roots are host-local. Each role offers only its own
tool alias. Both jobs are independent `--frozen -j4`, limit 2, one DAG attempt.
On workers verify tool availability **before** submission, setting `alias_name`
to that worker's alias and exporting the actual `WSL_VHD_MOUNT` on WSL:

```bash
CARGO_HOME="$cache" ./linux/rust-preflight "$alias_name" "$CI_STATE/snapshot" "$oid"
(cd "$CI_STATE/snapshot" && "$base/tools/frozen-cargo" metadata --frozen \
  --format-version 1 --filter-platform "$(rustc -vV | sed -n 's/^host: //p')" >/dev/null)
```

Stop on missing dependencies, disk/I/O errors or pin drift. Check both physical
and guest space (15 GiB minimum, allow more for Stasis and separate volumes).
Follow [installation](../../docs/INSTALL.md) for package preflight, existing
forced-command agents, user systemd limits and `UMask=0077`. Each agent must
use **its own** corresponding prepared state and alias. Don't switch states
while a run is live. Fleet access and activation are separate operator actions.

## Submit and verify (authorized coordinator only)

Use the `samsara_unit` Bash function and absolute `prefix` from
[INSTALL](../../docs/INSTALL.md), local SQLite and an isolated queue. Keep
`repo`, `oid`, `CI_STATE`, `base`, `D` from preparation. Run one repo at a time.

```bash
native=$prefix/bin/native
graph() { (cd "$CI_STATE" && "$native" "$@"); }
run=$(graph graph-submit "$repo" "$oid" 2)
printf '%s\n' "$run" > "$CI_STATE/run-id"
samsara_unit graph-fleet coordinator r2terra r2venus || echo 'inspect status before retry' >&2
graph graph-status "$run"
python3 "$D" verify "$CI_STATE" "$native" "$run" "$base/$repo-evidence"
```

For local execution **replace** the `samsara_unit` line with
`graph graph-local coordinator r2terra r2venus` and use the local descriptors.
Aliases alone do not prove physical hosts or wall-clock overlap. Record the
actual host mapping, versions and transport separately. `processed` is not a
pass. Only a newly written `verified.json` means the verifier accepted the run:
matching pins and plan, two successful first attempts on the expected aliases,
zero exits, cache misses, complete logs, positive test count and byte-checked
native log/result retrieval for each step. Keep the private output with the
reviewed manifests. Job IDs are local to a state, not globally unique.

## Failure and retry

* On timeout or lost reply, reconcile status in the original state first;
  don't blindly submit again. A consumer polls once. If still queued and no
  coordinator is active, poll the **same** queue again. If abandoning a live
  run, `graph graph-cancel "$run"` and confirm terminal status and stopped
  agents. Never treat disconnects or `DeadLetter` as success.
* Save `graph graph-status "$run" > "$CI_STATE/diagnosis.json"`. Inspect
  `error`, attempts and `progress.history`. For published evidence use e.g.
  `graph graph-log "$run" test 1 rusttest` and
  `graph graph-result "$run" test 1 rusttest` (or `build 1 rustbuild`).
  Missing references may mean execution never started or publication failed.
  Keep the original state, store and clean snapshot intact for retrieval.
* Fix capacity, tool/cache, permissions or transport before retry. For code
  failures use a reviewed new source pin, never patch the snapshot. Prepare a
  **new** base/state on each host, recompare pins and submit anew. Do not
  weaken the verifier for truncated logs, cache hits or failed checks. Preserve
  failed evidence separately; retire disposable directories only after review.
