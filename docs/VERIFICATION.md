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
