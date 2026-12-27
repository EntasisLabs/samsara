# Install Samsara from prebuilt binaries

Use a dedicated, unprivileged Unix account, Bash and Python 3.11+ (standard
library). Workers and fleet coordinators require Linux. Use only reviewed
code, tools and repositories: jobs can access other data owned by the same
user. Keep deployment credentials and SSH agents away from builds. See the
[security model](../SECURITY.md).

## Make a private, relocatable package

From a trusted Samsara checkout matching the binaries, set `bins` to an
existing directory containing both `samsara` and `native` for this OS and
architecture. Verify provenance, versions and libraries separately. Use a
trusted parent directory, not a workload checkout or shared writable tree.

```bash
set -eu
umask 077
bins="$HOME/prebuilt pair"
prefix="$HOME/Samsara 1"
python3 packaging/install.py --bin-dir "$bins" --prefix "$prefix"
export PATH="$prefix/bin:$PATH"
```

The **new** prefix is the package. No build, downloads, profile edits or
registration. Existing paths (including symlinks and empty directories) are
refused. Wait for success before use. Move the whole tree together, keeping
permissions and updating PATH. For upgrades install to a fresh prefix and
keep the previous one until its queue drains. State belongs **outside** the
prefix; removing the package must not delete run history.

* `bin/samsara` uses its sibling `bin/native`. Give agents the same PATH and
  private environment as the operator; no Medousa runtime is needed.
* Point a skill loader at `share/samsara/skills/samsara-ci` under the prefix,
  or import that entire directory including `scripts/summary.py` as a new
  skill. Use the PATH-aware skill revision matching the CLI, not the older
  checkout-only `./ci` instructions.
* Add `--with-mcp` **at install time** to require and copy
  `mcp/samsara_mcp.py` to `share/samsara/mcp/samsara_mcp.py`. Configure the
  stdio client separately with Python and that absolute script path as
  separate arguments, plus the adapter's required settings. Installation
  does not start a server or grant access.

## Check locally before using the CLI

For existing runs export the operator-provided absolute `CI_STATE` and store
settings. Never guess a state path or create a replacement for a missing
store. For a **new disposable** state only:

```bash
export CI_STATE="$HOME/Samsara demo state"
mkdir -m 700 "$CI_STATE"
samsara-preflight
```

Preflight is also available before installation via
`python3 packaging/preflight.py --bin-dir "$bins"`. Run it as the intended
user with the actual service PATH and umask. It exits 0 on success, 1 with
remedies or 2 for invalid options. It does not create state, run the engine,
submit work, contact SSH hosts, start services or repair configuration.

| Role | Local checks |
| --- | --- |
| default `client` | Executable pair, Python, umask 077, absolute user-owned accessible non-symlink mode-0700 state outside Git, free space on that filesystem |
| `--role local` | Also registry, system Git and `/usr/bin/id`, Linux, `systemd-run`, read-only user manager query and available cgroup v2 CPU, memory and PID controllers, Rust workflow tools |
| `--role coordinator` | As local but `/usr/bin/ssh` instead of Rust tools; for `graph-fleet` |
| `--role agent` | As local; for the forced-command worker |

Default minimum is 1024 MiB, **not** a build budget. Set e.g.
`--min-free-mib 16384` for larger workloads; separately budget caches,
concurrent targets, logs, DB and retention. Add `--packages` to a non-client
role for package graphs: check `workers.json` and `packages/catalog.json`
instead of assuming Rust tools. Operator JSON checks cover file safety,
parsing and nonempty top-level shape only. A pass does **not** validate
approvals, tool hashes, Rust versions, offline caches, unit creation,
store connectivity or SSH trust. Native admission and runtime checks still
apply. Review ACLs, parent directories and existing files for privacy.

## First graph with the installed pair

For an existing run just use `samsara --json status RUN` with its actual ID.
For a new Rust demo, follow [FIRST-RUN steps 1–2](FIRST-RUN.md) from the
checkout, **skip `cargo build --locked`**, and use the tutorial's fresh
`CI_STATE` instead of creating the example above. Keep `umask 077`. Verify
Rust 1.95+, rustfmt, Clippy, a native linker and offline dependencies. Do not
use real workload code until its full revision has been reviewed.

Worker management is operator-only. For the default local store, this Bash
function mirrors the `ci` unit limits using the installed native binary.
Keep `prefix` absolute. Do not forward secrets or arbitrary client arguments.
For other stores review [storage configuration](STORAGE.md) before launching;
do not mix stores between submission, polling and status.

```bash
samsara_unit() {
  local op=$1 name=$2
  shift 2
  [[ $name =~ ^[a-zA-Z0-9][a-zA-Z0-9_-]{0,47}$ ]] || return 2
  systemd-run --user --quiet --pipe --wait --collect --unit="rust-ci-$name" \
    --working-directory="$CI_STATE" --setenv="PATH=$PATH" -p UMask=0077 \
    -p KillMode=control-group -p TimeoutStopSec=2 -p MemoryMax=9G \
    -p TasksMax=512 -p CPUQuota=600% -p RuntimeMaxSec=3600 -p NoNewPrivileges=yes \
    "$prefix/bin/native" "$op" "$name" "$@"
}
```

After approval, in the same shell:

```bash
samsara-preflight --role local
reply=$(samsara --json submit demo "$rev" 2)
run=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["data"]["run_id"])' <<<"$reply")
printf 'Run: %s\n' "$run"
samsara_unit graph-work local1
samsara --json status "$run"
```

Save the ID; reconcile lost responses rather than resubmitting. Workers poll
once for eligible jobs, not necessarily yours. Check `data.id` and
`data.state`; only `Succeeded` is green, not a successful CLI or worker exit.

## Fleet checklist

1. Provision matching binaries, private state and clean independent clones
   with the same approved commits on each host. Use local absolute roots in
   each registry. For [package graphs](PACKAGE-GRAPHS.md) provision identical
   inventory, catalog and package bytes, then verify each alias's OS, arch,
   exact executable paths, hashes and helpers locally. Use a dedicated queue.
2. Run `samsara-preflight --role agent --packages` on each worker and
   `samsara-preflight --role coordinator --packages` on the coordinator.
   Omit `--packages` for legacy Rust graphs. Ensure user systemd is available
   even in noninteractive sessions and the unit limits above are delegated.
3. Separately configure trusted SSH aliases, dedicated restricted keys,
   independently verified pinned host keys and batch access. No PTY or
   forwarding. The forced command must accept only the literal
   `SSH_ORIGINAL_COMMAND` value `rust-ci-fleet-v1`, never evaluate it, and
   set fixed local paths, umask and state. For alias `alpha` launch the
   equivalent of `samsara_unit fleet-agent alpha` using a trusted wrapper;
   reserve stdin/stdout for the protocol. Never send coordinator store
   credentials to the agent.
4. Only after authorization, submit one reviewed smoke graph and poll with
   `samsara_unit graph-fleet coordinator alpha` (one to four distinct aliases).
   Check status and evidence before expanding. A disconnect is not success;
   check SSH policy, user manager, pins and tool availability before retrying.

Packaging regression tests: `python3 tests/test_install.py -v`. They use
throwaway prefixes and fixture executables/adapter, not live builds or SSH.
