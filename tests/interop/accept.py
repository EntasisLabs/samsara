"""Offline installed-CLI probe. Relay mode accepts argv as data, never shell code."""
import argparse
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile


def require(condition, message):
    if not condition:
        raise ValueError(message)


def fixture(root, env):
    repo = root / 'approved fixture'
    repo.mkdir()

    def git(*args):
        return subprocess.check_output(['git', *args], cwd=repo, env=env,
                                       text=True, timeout=15).strip()

    git('init', '-q', '--template=')
    (repo / 'ci.gr').write_text('pipeline Rust {\n    job "format" {\n        check fmt\n    }\n}\n')
    (repo / 'Cargo.lock').touch()
    git('add', 'ci.gr', 'Cargo.lock')
    git('-c', 'user.name=Fixture', '-c', 'user.email=test@example.invalid',
        'commit', '-qm', 'local only')
    oid = git('rev-parse', 'HEAD')
    entry = dict(id='demo', root=str(repo), commit=oid, workflow='ci.gr', checks=['fmt'])
    (root / 'state' / 'registry.json').write_text(json.dumps([entry]))
    return oid


def probe(binary, root, relay):
    for name in ('home', 'state', 'client', 'tmp'):
        (root / name).mkdir(mode=0o700)
    env = dict(PATH=os.defpath, HOME=str(root / 'home'), TMPDIR=str(root / 'tmp'),
               CI_STATE=str(root / 'state'), GIT_CONFIG_NOSYSTEM='1',
               GIT_TERMINAL_PROMPT='0', GIT_ALLOW_PROTOCOL='file')
    oid = fixture(root, env)
    print(json.dumps(dict(mode='relay' if relay else 'scripted', binary=str(binary),
                          cwd=str(root / 'client'), repo='demo', oid=oid, limit=1,
                          external_agent_verified=False)), flush=True)

    def cli(*args, invalid=False, observer=False):
        command = ['samsara', '--json', *args]
        if relay and not observer:
            print('Waiting for participant command', file=sys.stderr, flush=True)
            require(shlex.split(input()) == command, 'unexpected command; refused')
        result = subprocess.run([str(binary), *command[1:]], env=env, cwd=root / 'client',
                                stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
        reply = json.loads(result.stdout.decode('utf-8'))
        print(json.dumps(dict(actor='observer' if observer else 'client', argv=command,
                              exit=result.returncode, stdout=reply)), flush=True)
        require(type(reply['version']) is int and reply['version'] == 1 and
                reply['ok'] is (not invalid), 'wrong JSON envelope')
        if invalid:
            require(result.returncode > 0 and 'data' not in reply, 'expected failure')
            for field in ('code', 'message'):
                value = reply['error'][field]
                require(isinstance(value, str) and value.strip(), 'missing error ' + field)
        else:
            require(result.returncode == 0 and 'error' not in reply, 'expected success')
            return reply['data']

    run = cli('submit', 'demo', oid, '1')['run_id']
    require(isinstance(run, str) and re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_.:-]*', run),
            'invalid run id')

    def status(expected, observer=False):
        graph = cli('status', run, observer=observer)
        sub = graph['submission']
        require((graph['id'], sub['repo'], sub['commit'], sub['limit']) ==
                (run, 'demo', oid, 1), 'wrong run or fixture')
        require(graph['state'] == expected and graph['progress']['history'] == [] and
                graph['progress']['snapshot']['cancelled'] is (expected == 'Canceled'),
                'unexpected graph state or worker activity')

    status('Enqueued')
    status('Enqueued', observer=True)
    require(cli('cancel', run)['run_id'] == run, 'cancel id mismatch')
    status('Canceled')
    cli('submit', 'demo', 'not-an-oid', '1', invalid=True)
    cli('submit', 'demo', 'not-an-oid', '1', invalid=True, observer=True)
    status('Canceled', observer=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path, help='trusted local-only Samsara installation')
    parser.add_argument('--relay', action='store_true')
    args = parser.parse_args()
    os.umask(0o077)
    binary = args.binary.absolute()
    with tempfile.TemporaryDirectory(prefix='interop-', dir='/tmp') as tmp:
        probe(binary, Path(tmp).resolve(), args.relay)
    print(json.dumps(dict(contract='pass', external_agent_verified=False)))
