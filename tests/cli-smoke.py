"""Run with python3 -I tests/cli-smoke.py after building both debug binaries."""
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def cli(*args, error=None):
    p = sp.run(['samsara', '--json', *args], capture_output=True, timeout=8)
    assert not p.stderr and b'SECRET' not in p.stdout
    assert len(p.stdout.splitlines()) == 1
    response = json.loads(p.stdout)
    assert response['version'] == 1 and response['ok'] is (error is None), response
    if error:
        assert p.returncode and response['error']['code'] == error, response
        assert response['error']['message'] and 'data' not in response
    else:
        p.check_returncode()
        return response['data']


with tempfile.TemporaryDirectory() as temp:
    base = Path(temp).resolve()
    os.chdir(base)
    for key in ('CI_STATE', 'SAMSARA_HOME', 'SAMSARA_SURREAL_CONFIG'):
        os.environ.pop(key, None)
    install = base / 'installed bin'
    install.mkdir()
    os.environ['PATH'] = str(install) + os.pathsep + os.environ['PATH']
    for name in ('native', 'samsara'):
        shutil.copy(ROOT / 'target/debug' / name, install)
    native = install / 'native'
    skill = base / 'copied skill'
    shutil.copytree(ROOT / 'skills/samsara-ci', skill)
    assert b'CI_STATE' in sp.check_output(['samsara', '--help'])
    cli('status', 'job-1', error='invalid_state')
    for path in ('.', str(base / 'SECRET')):
        os.environ['CI_STATE'] = path
        cli('status', 'job-1', error='invalid_state')
    assert not (base / 'SECRET').exists()
    state = base / 'private state'
    state.mkdir(mode=0o700)
    os.environ['CI_STATE'] = str(state)
    cli('SECRET', error='invalid_arguments')
    cli('cancel', '../SECRET', error='invalid_run')
    cli('status', b'\xff', error='invalid_arguments')
    cli('wait', 'job-1', '3601', error='invalid_arguments')
    cli('submit', '../SECRET', 'a'*40, '1', error='invalid_repo')
    cli('submit', 'demo', 'HEAD', '1', error='invalid_oid')
    for limit in ('0', '5', '-1', 'SECRET'):
        cli('submit', 'demo', 'a'*40, limit, error='invalid_limit')
    assert not list(state.iterdir())

    sp.check_call(['git', 'init', '-q', 'demo'])
    shutil.copy(ROOT / 'workflows/diamond.gr', 'demo/ci.gr')
    Path('demo/Cargo.lock').touch()
    sp.check_call(['git', '-C', 'demo', 'add', 'ci.gr', 'Cargo.lock'])
    sp.check_call(['git', '-C', 'demo', '-c', 'user.name=Demo', '-c',
                   'user.email=demo@example.org', 'commit', '-qm', 'demo'])
    oid = sp.check_output(['git', '-C', 'demo', 'rev-parse', 'HEAD'], text=True).strip()
    (state / 'registry.json').write_text(json.dumps([dict(
        id='demo', root=str(base / 'demo'), commit=oid, workflow='ci.gr',
        checks=['fmt', 'clippy', 'test'])]))
    cli('submit', 'unapproved', oid, '1', error='native_error')
    cli('status', 'job-9999', error='native_error')
    run = cli('submit', 'demo', oid, '2')['run_id']
    status = cli('status', run)
    assert status == json.loads(sp.check_output([native, 'graph-status', run], cwd=state))
    assert status['id'] == run and status['submission']['commit'] == oid
    assert status['state'] == 'Enqueued'
    summary = sp.check_output(['python3', '-I', skill / 'scripts/summary.py'],
                              input=sp.check_output(['samsara', '--json', 'status', run]))
    assert json.loads(summary)['id'] == run
    cli('wait', run, '1', error='timeout')
    assert cli('status', run)['state'] == 'Enqueued'
    assert cli('cancel', run) == {'run_id': run}
    assert cli('wait', run, '2')['state'] == 'Canceled'
    assert b'Canceled' in sp.check_output(['samsara', 'status', run])
    assert not Path('jobs.db').exists()

    native.unlink()
    cli('status', run, error='native_unavailable')
    for script, code in [('echo SECRET; echo SECRET >&2; exit 1', 'native_error'),
                         ('echo SECRET', 'invalid_response'), ('exec sleep 20', 'timeout')]:
        native.write_text('#!/bin/sh\n' + script + '\n')
        native.chmod(0o755)
        cli('wait', run, '1', error=code)
    shutil.copy(ROOT / 'dashboard/samples/job-3.json', state / 'snapshot.json')
    native.write_text('#!/bin/sh\ncat snapshot.json\n')
    assert cli('wait', 'job-3', '2')['state'] == 'DeadLetter'
    human = sp.check_output(['samsara', 'status', 'job-3'])
    assert b'attempt 2' in human and b'exit 101' in human
    print('CLI smoke passed:', run, 'Enqueued -> Canceled')
