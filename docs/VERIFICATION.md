# Verification guide

Start with the [development checks](DEVELOPMENT.md). Passing unit tests alone does not exercise systemd or physical host failure.

| Exercise | What to inspect |
| --- | --- |
| `./ci plan stasis workflows/short.gr` | Source, compiled IR and commands; no work queued. |
| `dashboard/demo` | HTML from saved snapshots on stdout, not a live execution. |
| `python3 linux/fleet-verify` | Synthetic single-worker and two-worker runs, loss, cancellation, coordinator recovery and revocation. Compare outcomes, not a fixed timing threshold. |
| `python3 linux/graph-verify` | On Linux with user systemd: disposable Git repository, actual Cargo checks, retries, cancellation, loss and corrupt evidence rejection. |

Run from the checkout after `cargo build --locked`, with Git, Python 3.11+, rustfmt and Clippy available. Keep Python assertions enabled. The fault fixtures intentionally interrupt their own processes; use a disposable development account, not an active CI state. The graph fixture prints its retained state path for inspection.

The fleet exercise uses worker processes on one machine. It cannot establish resilience to an actual host outage, network partition or loss of the coordinator's disk. Do not put SQLite on a network share to simulate a cluster.

## MCP integration tests

Run from a trusted checkout with a warm Cargo cache, rustup, Git, Python 3.11+
and the [fixture prerequisites](../examples/dogfood/README.md). Use a clean
shell without live store settings. No SSH, running gateway or fleet required.

```sh
CARGO_INCREMENTAL=0 cargo build --frozen -j4 --bin native --bin samsara
python3 -B mcp/test_stdio.py -v
python3 -B mcp/test_local.py -v
python3 -B examples/dogfood/test_dogfood.py -v
python3 -B tests/test_install.py -v
```

| Evidence | Interpretation |
| --- | --- |
| `test_stdio.py` | Stub CLI: protocol, store pinning, permissions and bounded diagnostics. |
| `test_local.py` | Real CLI and disposable SQLite stores, conflicting run IDs, failed attempts, one-shot submit and cancellation. See the [separate client check](../mcp/README.md#transport-and-verification). |
| Local workflow test | Two local agents run Cargo. Read-only `samsara_status` checks the exact workflow commit, a failed test with nonzero exit, then `Succeeded` with no failures on a fresh corrected submission. Separate native verification rejects wrong placement and altered logs. |
| `DOGFOOD_REAL=1 python3 -B examples/dogfood/test_dogfood.py -v` | Requires the three local repositories and cached dependencies. All three fixtures passed snapshot, frozen host metadata and plan checks, reaching `Enqueued` in separate disposable stores. No real-pin build or suite runs in this test. |

### Two-host results

In a [two-machine run](RFC-0002.md), a Linux worker built Samsara in 21.3 seconds and a second worker ran the tests under WSL. **65 tests passed, 3 were ignored.**

Of two additional workloads, one passed and one stopped after five test failures. The failing binary passed on three isolated reruns. The cause remains unresolved; those reruns do not count as a successful distributed run.

Separately, a live MCP gateway exposed only `samsara_status` and returned both attempts and exit codes for a deliberately failed run. This checks read-only access, not permission to submit or cancel jobs.

## Private versioned staging

From a clean matching checkout with cached dependencies, use a new directory
outside Git under a trusted private parent (`parent`). The installer includes
the adapter, not a configured client, example repositories or state.

```bash
set -eu
umask 077
CARGO_INCREMENTAL=0 cargo build --release --frozen -j4 --bin samsara --bin native
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["package"]["version"])')
host=$(rustc -vV | awk '/^host:/ {print $2}')
out="$parent/samsara-$version-$host-$(git rev-parse --short=12 HEAD)"
python3 packaging/install.py --bin-dir "$PWD/target/release" --release-dir "$out"
git rev-parse HEAD > "$out/SOURCE_REVISION"
(cd "$out" && shasum -a 256 -c SHA256SUMS && tar tzf samsara.tar.gz)
```

Use native host builds (no target override). Expect only `samsara/` with the
CLI, native runner, preflight, skill and summary script, license and MCP adapter.
Compare with the inputs, then [extract, relocate and probe](#private-local-release-and-validation).
A scripted CLI pass is not a live agent or worker trial. A checksum verifies
bytes, not authorship; keep the archive and probe output private.

## Private local release and validation

From this checkout with Python 3.11+, set `prefix` to a trusted absolute installation path and `out` to a **new** directory in a private parent. Use a matching checkout: only the two executables come from the installation. The [installer](../packaging/install.py) stages them with preflight, skill, MCP and [license](../LICENSE), not state or other prefix contents.

```bash
set -eu
umask 077
python3 packaging/install.py --bin-dir "$prefix/bin" --release-dir "$out"
(cd "$out" && shasum -a 256 -c SHA256SUMS && tar xzf samsara.tar.gz)
mv "$out/samsara" "$out/relocated pair"
python3 -I tests/interop/accept.py "$out/relocated pair/bin/samsara"
```

Use `sha256sum -c SHA256SUMS` on Linux. Repeat with another output directory and compare archives with `cmp` (same inputs, Python and compression library). The checksum detects corruption, not authenticity. Keep these platform-specific, unsigned archives and probe logs private.

See [verification](VERIFICATION.md) for versioned staging and what each probe establishes.
