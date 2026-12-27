# Run your first self-hosted build

One Linux machine can queue and run jobs. The queue and logs stay on local disk. This walkthrough creates a small Git repository, runs four jobs and shows the test log. It does not install a service, open a port or change your project.

## Before you start

Use a dedicated, non-root account without secrets. Build scripts and tests run as that user. **Do not run untrusted pull requests.** See [Security](../SECURITY.md).

- Linux with a working systemd user session and cgroup v2 CPU, memory and process limits. Use a normal login, not a minimal container.
- Bash, Git, Python 3.11+, a C compiler and linker, and [Rust](https://www.rust-lang.org/tools/install) 1.95+ with Cargo, rustfmt and Clippy. With rustup, use `rustup component add rustfmt clippy` if needed.
- Internet access for the initial build (GitHub and crates.io). Leave Cargo's target directory at its default. No separate database or workflow compiler is required.

From the checkout, choose **either** `bash examples/first-run.sh` **or** the commands below in one Bash session. Both use a fresh private directory under your home folder. The script prints its path so you can inspect it after the run.

## 1. Create a disposable workload

This uses a new local Git repository and a dependency-free crate, not your production checkout. The [diamond workflow](../workflows/diamond.gr) fans out after formatting and joins again for verification.

```bash
set -eu
umask 077
unset SAMSARA_SURREAL_CONFIG
systemd-run --user --quiet --pipe --wait --collect true
cargo build --locked
base=$(mktemp -d "$HOME/samsara-demo.XXXXXXXX")
echo "Demo directory: $base"
repo="$base/demo"
export CI_STATE="$base/state"
mkdir -m 700 "$CI_STATE"
cargo new --lib --vcs git "$repo"
cp workflows/diamond.gr "$repo/ci.gr"
(cd "$repo" && cargo generate-lockfile --offline && cargo fmt)
git -C "$repo" add .gitignore Cargo.toml Cargo.lock src ci.gr
git -C "$repo" -c user.name=Demo -c user.email=demo@example.org commit -qm 'First workflow'
rev=$(git -C "$repo" rev-parse HEAD)
```

## 2. Approve the exact revision

The registry belongs to the operator, outside the workload. Keep it private. For an existing repository, review the entire revision and dependencies first. Use a clean, independent local clone with a `.git` directory, a committed lockfile and dependencies already available for offline builds.

```bash
python3 - "$repo" "$rev" <<'PY'
import json, os, pathlib, sys
approval = dict(id='demo', root=str(pathlib.Path(sys.argv[1]).resolve()),
                commit=sys.argv[2], workflow='ci.gr', checks=['fmt','clippy','test'])
with (pathlib.Path(os.environ['CI_STATE']) / 'registry.json').open('x') as f:
    json.dump([approval], f)
PY
```

This creates a new registry, never overwrites one. A branch name is not an approval. Review and update the pin deliberately for each new revision.

## 3. Submit, process and inspect

```bash
id=$(./ci graph-submit demo "$rev" 2)
echo "Run $id in $CI_STATE"
./ci graph-work local1
./ci graph-status "$id" > "$base/status.json"
python3 - "$base/status.json" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    run = json.load(f)
print(run['id'], run['state'])
for job in (run.get('progress') or {}).get('history', []):
    print(job['attempt']['id'], job['state'])
if run['state'] != 'Succeeded':
    sys.exit('Inspect status.json in the demo directory before continuing.')
PY
```

`2` is the concurrency limit. Only `Succeeded` means the run passed. The worker polls once for eligible work. Check the run status, not the worker exit code: look for successful `format`, `lint`, `tests` and `verify` jobs in `progress.history`. If interrupted, keep the same state and poll again after lease expiry and backoff. To cancel an active run from another shell, export the same absolute `CI_STATE` and use `./ci graph-cancel ID` with the printed ID.

```bash
./ci graph-log "$id" tests 1 test
./ci graph-result "$id" tests 1 test
```

The last three arguments select job, attempt number and check. Keep the state directory and repository together until you finish inspecting results. See [storage](STORAGE.md) for evidence retention and the [dashboard](../dashboard/README.md) for rendering snapshots.

## After the run

- **Inspect:** Set `export CI_STATE="/absolute/path/to/printed/directory/state"` using the actual demo directory, then run `./ci graph-status job-1` with the printed ID. The saved `status.json` is a snapshot. Keep logs private.
- **Clean up:** Once the worker has stopped, remove only the printed `samsara-demo.…` directory if you no longer need the sample, logs or database. This leaves your checkout and Cargo cache intact.
- **Use your own project:** Commit `ci.gr` and `Cargo.lock` in a trusted clone. Run `cargo fetch --locked` there as the worker user. Choose a new permanent private `CI_STATE` outside Git on local disk. Set `repo` to the clone's absolute path, recompute `rev`, and repeat steps 2–3 with a consistent repository ID and list of permitted checks. The worker command processes queued work once; for recurring builds you must arrange submission and polling yourself. See [installation and remote workers](INSTALL.md).

## If something goes wrong

| Symptom | What to check |
| --- | --- |
| Cannot connect to the user bus | Log in directly as the worker user. Check `systemctl --user status` before retrying. |
| Resource limits unavailable | Ask the host administrator to delegate `cpu`, `memory` and `pids` to the user manager. See [Linux setup](LINUX.md). |
| Missing `native` binary | Build from the checkout with `cargo build --locked` and no custom target directory. |
| Offline Cargo error | Fetch locked dependencies for the approved commit using the worker's toolchain and cache. |
| `DeadLetter` | The run failed. Inspect `status.json` and use `graph-log` with the failing job, attempt and check. |
