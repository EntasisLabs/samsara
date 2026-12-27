#!/usr/bin/env python3
"""Read-only local checks; no engine calls, writes to state, jobs or SSH probes."""
import argparse
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys


def check_state(min_mib):
    raw = os.environ.get('CI_STATE', '')
    state = Path(raw)
    if not state.is_absolute():
        yield 'export CI_STATE as an absolute path outside Git'
        return
    try:
        info = state.lstat()
        if (not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid()
                or stat.S_IMODE(info.st_mode) != 0o700 or not os.access(state, os.R_OK | os.W_OK | os.X_OK)):
            yield 'use a real, accessible CI_STATE directory owned by this user with mode 0700'
            return
        state = state.resolve(strict=True)
        if '.git' in state.parts or any(os.path.lexists(p / '.git') for p in (state, *state.parents)):
            yield 'move CI_STATE outside Git checkouts'
        free = shutil.disk_usage(state).free // (1 << 20)
        if free < min_mib:
            yield f'free space on CI_STATE filesystem: {free} MiB; need at least {min_mib} MiB'
    except OSError as exc:
        yield f'create or check CI_STATE (mkdir -m 700): {exc}'


def check_config(state, packages):
    configs = [('registry.json', list)]
    if packages:
        folder = state / 'packages'
        if folder.is_symlink() or not folder.is_dir():
            yield 'provision a real CI_STATE/packages directory'
            return
        configs.extend([('workers.json', dict), ('packages/catalog.json', dict)])
    for name, kind in configs:
        path = state / name
        try:
            info = path.lstat()
            if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid() or info.st_nlink != 1
                    or info.st_mode & 0o022 or info.st_size > 1 << 20):
                yield f'{name}: require operator-owned regular single-link file <=1 MiB, not group/world writable'
                continue
            data = json.loads(path.read_text(encoding='utf-8'))
            if not isinstance(data, kind) or not data:
                yield f'{name}: provision nonempty JSON {kind.__name__}'
        except (OSError, ValueError, RecursionError):
            yield f'{name}: provision readable operator JSON per onboarding guide'


def check_systemd():
    if sys.platform != 'linux':
        yield 'run workers and fleet coordinators on Linux with user systemd and cgroup v2'
        return
    if not shutil.which('systemd-run'):
        yield 'install systemd-run on PATH'
    try:
        result = subprocess.run(['/usr/bin/systemctl', '--user', 'show', '--property=ControlGroup', '--value'],
                                stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=5, check=True)
        group = result.stdout.strip()
        if not group.startswith('/') or group == '/' or '..' in Path(group).parts:
            raise ValueError()
    except (OSError, ValueError, subprocess.SubprocessError):
        yield 'enable a reachable user systemd manager; check /usr/bin/systemctl --user show -p ControlGroup'
        return
    try:
        controllers = (Path('/sys/fs/cgroup') / group.lstrip('/') / 'cgroup.controllers').read_text().split()
    except OSError:
        controllers = []
    missing = {'cpu', 'memory', 'pids'}.difference(controllers)
    if missing:
        yield 'delegate cgroup v2 controllers to the user manager: ' + ', '.join(sorted(missing))


def checks(args):
    if sys.version_info < (3, 11):
        yield 'use Python 3.11 or newer for onboarding'
    mask = os.umask(0o077)
    os.umask(mask)
    if mask != 0o077:
        yield f'current umask {mask:04o}; set umask 077 in the launching shell and service'
    for name in ('samsara', 'native'):
        binary = args.bin_dir / name
        if binary.is_symlink() or not binary.is_file() or not os.access(binary, os.X_OK):
            yield f'install matching sibling executable: {binary}'
    errors = list(check_state(args.min_free_mib))
    yield from errors
    if args.role == 'client':
        return
    if not errors:
        yield from check_config(Path(os.environ['CI_STATE']), args.packages)
    if not shutil.which('/usr/bin/id'):
        yield 'install /usr/bin/id for native operator-file ownership checks'
    if not shutil.which('git', path=os.defpath):
        yield 'install Git on the system default path (native clears the environment)'
    if args.role == 'coordinator' and not shutil.which('/usr/bin/ssh'):
        yield 'install the OpenSSH client at /usr/bin/ssh'
    if args.role != 'coordinator' and not args.packages:
        for name in ('cargo', 'rustc', 'rustfmt', 'cargo-clippy', 'cc'):
            if not shutil.which(name):
                yield f'provide {name} on PATH for the Rust workflow (Rust >=1.95 and native toolchain)'
    yield from check_systemd()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, default=Path(__file__).resolve().parent)
    parser.add_argument('--role', choices=['client', 'local', 'coordinator', 'agent'], default='client')
    parser.add_argument('--packages', action='store_true', help='SDK package graphs instead of legacy Rust')
    parser.add_argument('--min-free-mib', type=int, default=1024)
    args = parser.parse_args()
    if args.min_free_mib < 1 or (args.packages and args.role == 'client'):
        parser.error('require positive disk threshold and a non-client role for --packages')
    problems = list(checks(args))
    for problem in problems:
        print('FAIL:', problem, file=sys.stderr)
    if problems:
        return 1
    print(f'OK: {args.role} local prerequisites; no execution or connectivity tested')
    return 0


if __name__ == '__main__':
    sys.exit(main())
