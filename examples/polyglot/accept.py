"""Acceptance for this trusted fixture only. No shell or third-party modules."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile

SOURCE = Path(__file__).resolve().parent
PACKAGES = SOURCE.parents[1] / 'packages'
WORKFLOW = '.samsara/ci.gr'
EXPECTED = {
    'python': ['python3', '-m', 'unittest', 'discover'],
    'node': ['node', '--test', '--test-reporter=tap'],
    'rust': ['cargo', 'test', '--locked', '--offline'],
    'go': ['go', 'test', '-v', './...'],
    'zig': ['zig', 'test', 'zig/root.zig'],
}


def require(condition, detail):
    if not condition:
        raise RuntimeError(detail)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check(job):
    return f'{job}/{job}_test'


def verify_plan(binary, src, catalog):
    command = [binary, 'plan', src, catalog]
    data = subprocess.check_output(command)
    require(data == subprocess.check_output(command), 'unstable plan')
    plan = json.loads(data)
    require(plan['catalog'] == sha(catalog / 'catalog.json'), 'catalog digest')
    require(plan['workflow'] == sha(src / WORKFLOW), 'workflow digest')
    require(plan['steps'].keys() == EXPECTED.keys(), 'missing or extra jobs')
    for job, argv in EXPECTED.items():
        step, = plan['steps'][job]
        package = catalog / f'{job}.json'
        require(step['package'] == job and step['operation'] == job + '_test'
                and step['sha256'] == sha(package)
                and step['version'] == json.loads(package.read_bytes())['version']
                and step['tool'] == argv[0] and step['argv'] == argv, step)

    workflow = src / WORKFLOW
    text = workflow.read_text()
    for arg in ('discover: true', 'tap: true', 'locked: true', 'verbose: true',
                'root: "zig/root.zig"'):
        key = arg.split(':')[0]
        workflow.write_text(text.replace(arg, f'{key}: "invalid"'))
        bad = subprocess.run(command, capture_output=True, text=True)
        require(bad.returncode and key in bad.stderr, bad)
    workflow.write_text(text)
    package = catalog / 'zig.json'
    original = package.read_bytes()
    package.write_bytes(original + b' ')
    bad = subprocess.run(command, capture_output=True, text=True)
    require(bad.returncode and 'sha256 mismatch' in bad.stderr, bad)
    package.write_bytes(original)
    print('PASS deterministic five-job plan, pins, argv and argument rejection', flush=True)
    return data


def inventory(tmp, proof):
    workers = {name: dict(idle=True, tools={},
                          os={'Darwin': 'macos', 'Linux': 'linux'}[platform.system()],
                          arch={'arm64': 'aarch64'}.get(platform.machine(), platform.machine()))
               for name in ('a', 'b')}
    routes = {}
    for job, (tool, *_) in EXPECTED.items():
        path = shutil.which(tool)
        if not path:
            print(f'SKIP {job}: missing {tool}', flush=True)
            continue
        path = Path(path).absolute()
        if tool == 'cargo':
            if shutil.which('rustup'):
                path = Path(subprocess.check_output(['rustup', 'which', 'cargo'], text=True).strip())
            if proof:
                # RFC0 clears PATH entirely; only this local slot needs a launcher.
                launcher = tmp / 'cargo'
                launcher.write_text(f'#!{sys.executable} -I\nimport os, sys\n'
                                    f'os.environ["PATH"] = {str(path.parent)!r} + ":/usr/bin:/bin"\n'
                                    f'os.execv({str(path)!r}, [{str(path)!r}, *sys.argv[1:]])\n')
                launcher.chmod(0o700)
                path = launcher
        worker = ('a', 'b')[len(routes) % 2]
        workers[worker]['tools'][tool] = dict(path=str(path), sha256=sha(path))
        routes[job] = worker
    require(len(routes) >= 2, 'need at least two available toolchains')
    return workers, routes


def proof_run(binary, tmp, src, data, workers, routes):
    plan = tmp / 'plan.json'
    plan.write_bytes(data)
    policy = tmp / 'policy.json'
    policy.write_text(json.dumps(dict(plan_sha256=sha(plan), workers=workers,
                                      allow=list(map(check, EXPECTED)))))
    run = subprocess.run([binary, 'run', src, plan, policy, tmp / 'run'],
                         capture_output=True, text=True, timeout=660)
    print(run.stdout, run.stderr)
    require(run.returncode == (0 if len(routes) == len(EXPECTED) else 3), run.returncode)
    state = json.loads(run.stdout.splitlines()[-1])
    require(state['jobs'] == {job: {'Finished': [1, 'Succeeded']} for job in routes}, state)
    for job, worker in routes.items():
        require(f'{job} #1 -> {worker}' in run.stderr.splitlines(), job)


def verify_report(report, routes):
    progress = report['progress']
    require(report['state'] == 'Succeeded' and not progress['skipped'], report)
    history = progress['history']
    require(len(history) == len(routes) and len(set(routes.values())) >= 2, history)
    require({row['attempt']['id'] for row in history} == routes.keys(), history)
    for row in history:
        job = row['attempt']['id']
        step, = row['steps']
        require(row['state'] == 'Succeeded' and row['attempt']['number'] == 1
                and row['worker'] == routes[job] and step['exit'] == 0
                and step['check'] == job + '_test' and step.get('cache') != 'hit', row)
        print(f"PASS {step['check']} on {row['worker']}")


def native_run(binary, operator, src, workers, routes):
    # A partial smoke run removes only unavailable fixture blocks in the copy.
    workflow = src / WORKFLOW
    for job in EXPECTED.keys() - routes.keys():
        text, count = re.subn(rf'    job "{job}" {{\n[^{{}}]+}}\n', '', workflow.read_text())
        require(count == 1, job)
        workflow.write_text(text)

    def git(*args):
        return subprocess.check_output(['git', *args], cwd=src, text=True,
                                       env={'PATH': os.environ['PATH'], 'HOME': str(operator),
                                            'GIT_CONFIG_NOSYSTEM': '1', 'GIT_AUTHOR_DATE': '2000-01-01T00:00:00Z',
                                            'GIT_COMMITTER_DATE': '2000-01-01T00:00:00Z'}).strip()

    git('init', '-q')
    git('add', '.')
    git('-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.org', 'commit', '-qm', 'polyglot')
    oid = git('rev-parse', 'HEAD')
    registration = dict(id='poly', root=str(src), commit=oid, workflow=WORKFLOW,
                        checks=list(map(check, routes)))
    (operator / 'registry.json').write_text(json.dumps([registration]))
    (operator / 'workers.json').write_text(json.dumps(workers))

    def native(*args):
        return subprocess.check_output([binary, *args], cwd=operator, timeout=660, text=True).strip()

    identity = native('graph-submit', 'poly', oid, '2')
    print('submitted', oid, identity, flush=True)
    print(native('graph-local', 'coordinator', 'a', 'b'))
    verify_report(json.loads(native('graph-status', identity)), routes)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, default=SOURCE.parents[1] / 'target/debug')
    parser.add_argument('--proof', action='store_true', help='RFC0 process slots instead of native fleet')
    parser.add_argument('--available', action='store_true', help='permit partial smoke coverage')
    args = parser.parse_args()
    binaries = args.bin_dir.resolve()
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory).resolve()
        require(not any((root / '.git').exists() for root in tmp.parents),
                'choose TMPDIR outside Git checkouts')
        operator = tmp / 'operator'
        operator.mkdir(mode=0o700)
        catalog = shutil.copytree(PACKAGES, operator / 'packages')
        src = shutil.copytree(SOURCE, tmp / 'source', ignore=shutil.ignore_patterns(
            '.git', 'target', '__pycache__', '.zig-cache', 'zig-out'))
        data = verify_plan(binaries / 'universal', src, catalog)
        workers, routes = inventory(tmp, args.proof)
        partial = len(routes) != len(EXPECTED)
        if partial and not args.available:
            sys.exit('Incomplete fleet; use --available for partial smoke only')
        if args.proof:
            proof_run(binaries / 'universal', tmp, src, data, workers, routes)
        else:
            native_run(binaries / 'native', operator, src, workers, routes)
        print('PARTIAL' if partial else 'PASS', 'proof slots' if args.proof else 'native fleet',
              f'{len(routes)}/{len(EXPECTED)} jobs')


if __name__ == '__main__':
    main()
