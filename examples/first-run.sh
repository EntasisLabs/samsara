#!/usr/bin/env bash
# Run from the Samsara checkout. See docs/FIRST-RUN.md.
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

python3 - "$repo" "$rev" <<'PY'
import json, os, pathlib, sys
approval = dict(id='demo', root=str(pathlib.Path(sys.argv[1]).resolve()),
                commit=sys.argv[2], workflow='ci.gr', checks=['fmt','clippy','test'])
with (pathlib.Path(os.environ['CI_STATE']) / 'registry.json').open('x') as f:
    json.dump([approval], f)
PY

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

./ci graph-log "$id" tests 1 test
./ci graph-result "$id" tests 1 test
