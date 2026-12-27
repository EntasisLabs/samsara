#!/usr/bin/env bash
# Exercise a copied skill from outside the checkout. No live workers required.
set -euo pipefail
unset SAMSARA_SURREAL_CONFIG
export SAMSARA_HOME=$(cd "$(dirname "$0")/.." && pwd -P)
base=$(mktemp -d "${TMPDIR:-/tmp}/skill.XXXXXXXX")
trap 'rm -rf "$base"' EXIT
cd "$base"
base=$PWD
skill="$base/copied skill"
cp -R "$SAMSARA_HOME/skills/samsara-ci" "$skill"
summary() { python3 -I "$skill/scripts/summary.py"; }
for n in 1 2 3; do
  summary < "$SAMSARA_HOME/dashboard/samples/job-$n.json" > "$n.json"
done
python3 -I - <<'PY'
import json
runs = [json.load(open(f'{n}.json')) for n in (1, 2, 3)]
assert [r['state'] for r in runs] == ['Succeeded', 'Canceled', 'DeadLetter']
assert [h['attempt'] for h in runs[2]['history'] if h['job']=='bad'] == [1, 2]
assert runs[2]['history'][1]['steps'] == [{'check':'test', 'exit':101}]
PY
if echo '{}' | summary 2>/dev/null; then exit 1; fi
export CI_STATE="$base/state"
mkdir -m 700 "$CI_STATE"
git init -q demo
cp "$SAMSARA_HOME/workflows/diamond.gr" demo/ci.gr
touch demo/Cargo.lock
git -C demo add ci.gr Cargo.lock
git -C demo -c user.name=Demo -c user.email=demo@example.org commit -qm demo
oid=$(git -C demo rev-parse HEAD)
python3 -I - "$oid" <<'PY'
import json, os, sys
with open('state/registry.json', 'x') as f:
    json.dump([dict(id='demo', root=os.path.realpath('demo'), commit=sys.argv[1],
                    workflow='ci.gr', checks=['fmt','clippy','test'])], f)
PY
run=$("$SAMSARA_HOME/ci" graph-submit demo "$oid" 2)
"$SAMSARA_HOME/ci" graph-status "$run" | summary
"$SAMSARA_HOME/ci" graph-cancel "$run" >/dev/null
"$SAMSARA_HOME/ci" graph-status "$run" | summary | python3 -I -c '
import json, sys
r=json.load(sys.stdin)
assert (r["id"],r["commit"],r["state"]) == (sys.argv[1],sys.argv[2],"Canceled")' "$run" "$oid"
