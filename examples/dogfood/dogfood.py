"""Prepare isolated native package graphs. No SSH, service or live state edits."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess as sp
import sys


# Source, reviewed parent, Cargo selection. Never resolve a moving branch.
PINS = {
    'grapheme': ('grapheme/grapheme', 'e3ffe2639c11022b8359d690ad65185e1ef481d2',
                 ['-p', 'grapheme-compiler', '-p', 'grapheme-artifact']),
    'stasis': ('stasis/stasis', '3b2e7581b6e9366192b06b41c7ea7c2db0c925d4',
               ['-p', 'stasis-rs', '--features', 'native']),
    'samsara': ('samsara', '638fd2c9c29e9a0f11a91a682a898485c9ed8e6d', []),
}
ROUTES = {'build': 'r2terra', 'test': 'r2venus'}
FLOW = 'dogfood.gr'
PIPELINE = '''pipeline CI {
  job "build" { max_attempts 1 step rustbuild() }
  job "test" { max_attempts 1 step rusttest() }
}
'''


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def write(path, obj):
    with path.open('x') as f:
        json.dump(obj, f, indent=2, sort_keys=True)
        f.write('\n')


def git(root, *args):
    env = dict(PATH=os.environ['PATH'], GIT_ALLOW_PROTOCOL='file', GIT_NO_LAZY_FETCH='1',
               GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull, GIT_TERMINAL_PROMPT='0')
    for role in ('AUTHOR', 'COMMITTER'):
        env.update({f'GIT_{role}_NAME': 'Dogfood', f'GIT_{role}_EMAIL': 'ci@example.invalid',
                    f'GIT_{role}_DATE': '2000-01-01T00:00:00Z'})
    return sp.check_output(['git', '--no-replace-objects', '-c', 'core.hooksPath=/dev/null',
                            *args], cwd=root, env=env, text=True).strip()


def snapshot(source, parent, dest):
    require(re.fullmatch('[a-f0-9]{40}', parent), 'expected full commit')
    source = source.resolve(strict=True)
    require((source / '.git').exists() and not dest.is_relative_to(source), 'unsafe source')
    dest.mkdir()
    git(dest, 'init', '-q', '--template=')
    git(dest, 'fetch', '-q', '--no-tags', '--depth=1', source.as_uri(), parent)
    tree = git(dest, 'ls-tree', '-rz', parent).split('\0')
    require(all(line.startswith(('100644 blob ', '100755 blob ')) for line in tree if line),
            'native graphs require regular files')
    require(git(dest, 'cat-file', '-t', parent + ':Cargo.lock') == 'blob', 'missing lock')
    git(dest, 'checkout', '-q', '--detach', parent)
    with (dest / FLOW).open('xb') as f:
        f.write(PIPELINE.encode())
    (dest / FLOW).chmod(0o644)
    git(dest, 'add', '-f', FLOW)
    git(dest, 'commit', '-qm', 'Add Samsara dogfood graph')
    require(git(dest, 'diff', '--name-status', parent, 'HEAD') == 'A\t' + FLOW and
            not git(dest, 'status', '--porcelain', '--ignored'), 'unexpected snapshot changes')
    return git(dest, 'rev-parse', 'HEAD')


def worker(folder, cargo, home):
    # Native package agents clear the environment. Pin the real toolchain, not rustup proxies.
    cargo = cargo.resolve(strict=True)
    rustc = cargo.with_name('rustc')
    home = home.resolve(strict=True)
    require(cargo.name == 'cargo' and home.is_dir(), 'expected real cargo and offline cache')
    hashes = {str(p): sha(p.read_bytes()) for p in (cargo, rustc)}
    folder.mkdir(mode=0o700)
    launcher = folder.resolve() / 'frozen-cargo'
    launcher.write_text(f'''#!/usr/bin/python3 -I
import hashlib, os, sys
for path, digest in {hashes!r}.items():
    with open(path, 'rb') as f:
        if hashlib.sha256(f.read()).hexdigest() != digest:
            sys.exit('toolchain drift: ' + path)
os.environ.update(PATH={str(cargo.parent)!r} + ':/usr/bin:/bin', CARGO_HOME={str(home)!r},
                  CARGO_PROFILE_DEV_DEBUG='0', CARGO_INCREMENTAL='0', CARGO_NET_OFFLINE='true')
os.execv({str(cargo)!r}, [{str(cargo)!r}, *sys.argv[1:]])
''')
    launcher.chmod(0o700)
    write(folder / 'slot.json', dict(os='macos' if sys.platform == 'darwin' else sys.platform,
                                     arch={'arm64': 'aarch64'}.get(platform.machine(), platform.machine()),
                                     tool=dict(path=str(launcher), sha256=sha(launcher.read_bytes()))))


def operations(repo):
    return [dict(name='rust' + job, tool='cargo' + job, parameters=[],
                 args=[job, '--frozen', '-j4', *PINS[repo][2]]) for job in ROUTES]


def prepare(root, repo, source, terra, venus, dest=None):
    relative, parent, _ = PINS[repo]
    root = root.resolve()
    source = (source or Path.home() / relative).resolve(strict=True)
    require(not root.is_relative_to(source), 'choose output outside source')
    require(not any((p / '.git').exists() or p.name == '.git' for p in root.parents),
            'native state must be outside Git')
    root.mkdir(mode=0o700)
    dest = dest.resolve() if dest else root / 'snapshot'
    commit = snapshot(source, parent, dest)
    packages = root / 'packages'
    packages.mkdir()
    package = packages / 'dogfood.json'
    pin = dict(id='dogfood', version='1.0.0')
    ops = operations(repo)
    write(package, dict(sdk=1, **pin, operations=ops))
    write(packages / 'catalog.json', dict(sdk=1, packages=[dict(**pin, sha256=sha(package.read_bytes()))]))
    slots = {}
    for op, alias, path in zip(ops, ROUTES.values(), (terra, venus)):
        slot = json.loads(path.read_bytes())
        tool = slot['tool']
        require(Path(tool['path']).is_absolute() and re.fullmatch('[a-f0-9]{64}', tool['sha256']),
                'invalid worker tool')
        slots[alias] = dict(os=slot['os'], arch=slot['arch'], idle=True, tools={op['tool']: tool})
    write(root / 'workers.json', slots)
    write(root / 'registry.json', [dict(id=repo, root=str(dest), commit=commit, workflow=FLOW,
                                       checks=['dogfood/' + op['name'] for op in ops])])
    files = ('workers.json', 'packages/catalog.json', 'packages/dogfood.json')
    write(root / 'manifest.json', dict(repo=repo, parent=parent, commit=commit,
          sha256={name: sha((root / name).read_bytes()) for name in files}))
    return commit


def check_plan(root, status, manifest):
    repo, parent, commit = (manifest[k] for k in ('repo', 'parent', 'commit'))
    sub = status['submission']
    dest = Path(sub['root'])
    require(parent == PINS[repo][1] and sub['repo'] == repo and sub['commit'] == commit
            and sub['workflow'] == FLOW and sub['limit'] == 2, 'wrong submission')
    require(git(dest, 'rev-parse', 'HEAD') == commit and git(dest, 'rev-parse', 'HEAD^') == parent
            and git(dest, 'diff', '--name-status', parent, commit) == 'A\t' + FLOW
            and sub['plan']['source'] == PIPELINE, 'wrong overlay')
    ir = sub['plan']['ir']
    hashes = {'workers.json': sub['inventory'], 'packages/catalog.json': ir['catalog'],
              'packages/dogfood.json': sha((root / 'packages/dogfood.json').read_bytes())}
    require(hashes == manifest['sha256'], 'operator pin drift')
    expected = []
    for job, op in zip(ROUTES, operations(repo)):
        argv = [op['tool'], *op['args']]
        expected.append(dict(id=job, needs=[], max_attempts=1, steps=[dict(id=op['name'], argv=argv)]))
        require(ir['steps'][job] == [dict(argv=argv, operation=op['name'], tool=op['tool'],
                package='dogfood', version='1.0.0', sha256=hashes['packages/dogfood.json'])],
                f'{job}: package mismatch')
    require(sub['plan']['jobs'] == expected, 'wrong jobs or dependencies')


def verify(root, native, run, out):
    require('SAMSARA_SURREAL_CONFIG' not in os.environ, 'use dedicated local state')
    def cli(command, *args):
        return sp.check_output([native, 'graph-' + command, run, *args], cwd=root)

    out.mkdir(mode=0o700)
    status = json.loads(cli('status'))
    write(out / 'status.json', status)
    manifest = json.loads((root / 'manifest.json').read_bytes())
    write(out / 'manifest.json', manifest)
    require(status['id'] == run and status['state'] == 'Succeeded',
            f"{run}: {status['state']}; inspect {out}/status.json")
    check_plan(root, status, manifest)
    progress = status['progress']
    require(not progress['skipped'] and len(progress['history']) == 2 and
            progress['snapshot'] == dict(cancelled=False, jobs={
                job: {'Finished': [1, 'Succeeded']} for job in ROUTES}), 'incomplete graph')
    summary = {}
    for row in progress['history']:
        job = row['attempt']['id']
        require(job not in summary and row['worker'] == ROUTES[job] and row['state'] == 'Succeeded'
                and row['attempt']['number'] == 1, f'{job}: unexpected route or attempt')
        step, = row['steps']
        check = 'rust' + job
        require(step['check'] == check and step['exit'] == 0 and step['cache'] == 'miss'
                and step['log_ref']['truncated'] is False, f'{job}: not a fresh complete pass')
        for kind in ('log', 'result'):
            data = cli(kind, job, '1', check)
            ref = step[kind + '_ref']
            require(data and len(data) == ref['bytes'] and sha(data) == ref['sha256'],
                    f'{job}: invalid {kind}')
            (out / f'{job}.{kind}').write_bytes(data)
            if kind == 'result':
                require(json.loads(data) == dict(version=1, run=run, repo=manifest['repo'],
                        commit=manifest['commit'], attempt=row['attempt'], native_attempt=row['native_attempt'],
                        check=check, state='Succeeded', exit=0, elapsed_ms=step['elapsed_ms'],
                        log_ref=step['log_ref']), f'{job}: result mismatch')
            elif job == 'test':
                require(re.search(rb'(?m)^test result: ok\. [1-9]\d* passed;', data), 'no passing tests')
        summary[job] = dict(worker=row['worker'], elapsed_ms=step['elapsed_ms'],
                            log=step['log_ref']['sha256'], result=step['result_ref']['sha256'])
    write(out / 'verified.json', dict(run=run, **manifest, jobs=summary))


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest='action', required=True)
    w = actions.add_parser('worker', help='generate host-local Cargo tool and descriptor')
    for name in ('folder', 'cargo', 'cargo_home'):
        w.add_argument(name, type=Path)
    p = actions.add_parser('prepare', help='create new private state; print overlay commit')
    p.add_argument('repo', choices=PINS)
    for name in ('state', 'terra', 'venus'):
        p.add_argument(name, type=Path)
    p.add_argument('--source', type=Path)
    p.add_argument('--snapshot', type=Path)
    v = actions.add_parser('verify', help='retrieve and check fresh evidence')
    v.add_argument('state', type=Path)
    v.add_argument('native', type=Path)
    v.add_argument('run')
    v.add_argument('output', type=Path)
    a = parser.parse_args()
    if a.action == 'worker':
        worker(a.folder, a.cargo, a.cargo_home)
    elif a.action == 'prepare':
        print(prepare(a.state, a.repo, a.source, a.terra, a.venus, a.snapshot))
    else:
        verify(a.state, a.native.resolve(strict=True), a.run, a.output)
        print(a.output / 'verified.json')


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, sp.CalledProcessError) as error:
        sys.exit(f'dogfood: {error}')
