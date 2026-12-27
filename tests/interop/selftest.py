"""Simulation only: exercise the probe, not Samsara or any external agent."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile

FAKE = '''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
state = Path(os.environ['CI_STATE'])
assert Path.cwd() == state.parent / 'client'
assert 'SAMSARA_SURREAL_CONFIG' not in os.environ
pin, = json.loads((state / 'registry.json').read_text())
flag = state / 'canceled'
_, mode, op, *args = sys.argv
assert mode == '--json'
if op == 'submit' and args[1] == 'not-an-oid':
    print(json.dumps(dict(version=1, ok=False, error=dict(code='invalid', message='bad oid'))))
    sys.exit(2)
if op == 'submit':
    assert args == [pin['id'], pin['commit'], '1']
else:
    assert args == ['job-7']
data = dict(run_id='job-7')
if op == 'cancel':
    flag.touch()
if op == 'status':
    data = dict(id='job-7', state='Canceled' if flag.exists() else 'Enqueued',
                submission=dict(repo='demo', commit=pin['commit'], limit=1),
                progress=dict(history=[], snapshot=dict(cancelled=flag.exists())))
print(json.dumps(dict(version=1, ok=True, data=data)))
'''

with tempfile.TemporaryDirectory() as tmp:
    fake = Path(tmp).resolve() / 'simulated-cli'
    fake.write_text(FAKE)
    fake.chmod(0o700)
    command = [sys.executable, '-I', str(Path(__file__).with_name('accept.py')), str(fake)]
    result = subprocess.check_output(command, text=True)
    rows = list(map(json.loads, result.splitlines()))
    assert rows[-1] == {'contract': 'pass', 'external_agent_verified': False}
    assert not Path(rows[0]['cwd']).exists()
    with subprocess.Popen(command + ['--relay'], text=True, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as proc:
        oid = json.loads(proc.stdout.readline())['oid']
        commands = [' '.join(row['argv']).replace(rows[0]['oid'], oid)
                    for row in rows if row.get('actor') == 'client']
        output, _ = proc.communicate('\n'.join(commands) + '\n', timeout=30)
        assert proc.returncode == 0 and json.loads(output.splitlines()[-1]) == rows[-1]
    for old, new, reason in [
        ("dict(id='job-7'", "dict(id='other'", 'wrong run'),
        ('flag.touch()', 'pass', 'unexpected graph state'),
        ('sys.exit(2)', 'sys.exit(0)', 'expected failure'),
        ('data=data)))', "data=data)))\nprint('{}')", 'Extra data'),
    ]:
        fake.write_text(FAKE.replace(old, new))
        bad = subprocess.run(command, capture_output=True, text=True)
        assert bad.returncode and reason in bad.stderr, bad.stderr
print('Simulation passed: scripted, relay, wrong ID, ignored cancel, zero error exit, extra JSON')
