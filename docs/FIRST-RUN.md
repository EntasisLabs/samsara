# Run your first graph

Use a dedicated Linux account with Bash, Git, Python 3.11+, Rust 1.95+, rustfmt, Clippy, a working native toolchain and a user systemd manager with delegated cgroup v2 CPU, memory and PID controllers. Run from the Samsara checkout in one shell. Leave Cargo's target directory at its default.

## 1. Create a disposable workload

This uses a new local Git repository and a dependency-free crate, not your production checkout. The [diamond workflow](../workflows/diamond.gr) fans out after formatting and joins again for verification.

```bash
set -eu
cargo build --locked
base=$(mktemp -d)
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
./ci graph-status "$id"
```

`2` is the concurrency limit. The worker polls once for eligible work. Check the run status, not the worker exit code: look for successful `format`, `lint`, `tests` and `verify` jobs in `progress.history`. If interrupted, keep the same state and poll again after lease expiry and backoff. To cancel an active run from another shell, export the same absolute `CI_STATE` and use `./ci graph-cancel ID` with the printed ID.

```bash
./ci graph-log "$id" tests 1 test
./ci graph-result "$id" tests 1 test
```

The last three arguments select job, attempt number and check. Keep the state directory and repository together until you finish inspecting results. See [storage](STORAGE.md) for evidence retention and the [dashboard](../dashboard/README.md) for rendering snapshots.
