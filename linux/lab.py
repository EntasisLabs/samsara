#!/usr/bin/env python3
"""Bounded bench workers and resumable winner collection for ./ci."""
import argparse
from collections import Counter
import functools
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess as sp
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
CI = ROOT / 'ci'
ARGV = ['python3', '-I', '-c', "print(__import__('hashlib').pbkdf2_hmac('sha256',b'samsara',b'lab-v1',2000000).hex())"]
SIZES = (10, 100, 1000)
NAME = r'[A-Za-z0-9_-]{1,80}'
STOP = threading.Event()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def report(**fields):
    print(json.dumps(dict(time=time.time(), **fields)), flush=True)


def call(*args, timeout=30):
    return sp.check_output(args, cwd=ROOT, timeout=timeout, stderr=sp.DEVNULL, text=True).strip()


@functools.lru_cache(maxsize=1)
def baseline():
    return hashlib.pbkdf2_hmac('sha256', b'samsara', b'lab-v1', 2_000_000).hex() + '\n'


def configured():
    cfg = Path(os.environ.get('SAMSARA_SURREAL_CONFIG', ''))
    require(cfg.is_absolute() and cfg.is_file() and os.access(cfg, os.R_OK)
            and not cfg.stat().st_mode & 0o077, 'need private absolute SAMSARA_SURREAL_CONFIG')
    for path in (CI, ROOT / 'target/debug/native'):
        require(path.is_file() and os.access(path, os.X_OK), f'missing executable {path}')
    require('SAMSARA_SURREAL_CONFIG' in CI.read_text(), 'need shared-queue ./ci')


def resources(state):
    mem = Path('/proc/meminfo').read_text()
    available = int(next((line.split()[1] for line in mem.splitlines()
                          if line.startswith('MemAvailable:')), 0)) // 1024
    return dict(cpus=len(os.sched_getaffinity(0)), ram_mib=available,
                disk_mib=shutil.disk_usage(state).free >> 20, load1=os.getloadavg()[0])


def ready(full=True):
    configured()
    state = Path(os.environ.get('CI_STATE') or ROOT / '.ci')
    state.mkdir(parents=True, exist_ok=True)
    stats = resources(state)
    require(stats['cpus'] and stats['ram_mib'] >= 512 and stats['disk_mib'] >= 512
            and os.access(state, os.W_OK | os.X_OK), f'unhealthy: {stats}')
    for tool in ('rustc', 'python3', 'systemd-run', 'systemctl'):
        require(shutil.which(tool), f'missing {tool}')
    version = call('rustc', '-V', timeout=5)
    require(re.match(r'rustc \d+\.\d+\.\d+', version), 'invalid rustc -V')
    call('python3', '-I', '-c', 'from hashlib import pbkdf2_hmac', timeout=5)
    if full:
        call('systemctl', '--user', 'show', '--property=Version', timeout=5)
        require(call(*ARGV, timeout=15) + '\n' == baseline(), 'benchmark mismatch')
    return dict(stats, rustc=version)


def once(name, deadline):
    # ./ci launches a transient service, not a descendant of systemd-run.
    proc = sp.Popen([CI, 'work', name], cwd=ROOT, stdout=sp.DEVNULL,
                    stderr=sp.DEVNULL, start_new_session=True)
    try:
        while proc.poll() is None:
            if STOP.wait(0.2) or time.monotonic() >= deadline:
                raise TimeoutError('worker interrupted or stalled')
        require(proc.returncode == 0, f'work exited {proc.returncode}')
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
            call('systemctl', '--user', 'stop', f'rust-ci-{name}.service', timeout=8)


def worker(name, seconds):
    require(re.fullmatch(NAME, name), 'invalid worker name')
    end = time.monotonic() + seconds
    delay, refresh = 1, 0
    while not STOP.is_set() and time.monotonic() < end:
        try:
            now = time.monotonic()
            stats = ready(now >= refresh)
            if now >= refresh:
                report(worker=name, ready=True, **stats)
                refresh = now + 60
            if STOP.is_set() or time.monotonic() >= end:
                break
            once(name, min(end, time.monotonic() + 90))
            delay, pause = 1, 0.3
        except (ValueError, OSError, sp.SubprocessError) as err:
            if STOP.is_set():
                if not isinstance(err, TimeoutError):
                    raise
                break
            report(worker=name, error=str(err), retry_seconds=delay)
            pause, delay, refresh = delay, min(30, delay * 2), 0
        STOP.wait(max(0, min(pause, end - time.monotonic())))
    report(worker=name, stopped=True)


def save(path, obj, tmp=None):
    tmp = tmp or path.with_suffix('.tmp')
    tmp.write_text(json.dumps(obj) + '\n')
    tmp.replace(path)


def submit(folder, count):
    configured()
    folder.mkdir(mode=0o700)
    (folder / 'results').mkdir()
    manifest = dict(count=count, ids=[], baseline=baseline(), started=time.time())
    save(folder / 'manifest.json', manifest)
    for _ in range(count):
        # Never retry ambiguous enqueues: the server may have committed already.
        job = call(CI, 'submit', 'bench')
        require(re.fullmatch(r'job-\d+', job) and job not in manifest['ids'], 'bad or duplicate submission')
        manifest['ids'].append(job)
        save(folder / 'manifest.json', manifest)
    report(submitted=count, folder=str(folder))


def manifest_for(folder):
    m = json.loads((folder / 'manifest.json').read_text())
    ids = m['ids']
    require(isinstance(ids, list) and m['count'] in SIZES and len(set(ids)) == len(ids) == m['count']
            and all(re.fullmatch(r'job-\d+', j) for j in ids), 'incomplete or invalid manifest')
    require(m['baseline'] == baseline(), 'wrong baseline')
    return m


def winner(job, record):
    r = record['result']
    run, = r['jobs']
    step, = run['steps']
    log, = step['logs']
    attempt = run['attempt']
    n = attempt['native_attempt']
    spec, = r['workflow']['jobs']
    command, = spec['steps']
    output = baseline().encode()
    require(r['run_id'] == job == attempt['native_job_id'] and r['version'] == 1
            and re.fullmatch(NAME, attempt['worker_id']) and type(n) is int and n >= 1,
            f'{job}: identity mismatch')
    require(r['workflow']['id'] == 'bench' and spec['id'] == run['job_id'] == 'native'
            and command['argv'] == ARGV and command['id'] == step['step_id'] == 'step-0'
            and r['state'] == run['state'] == step['state'] == 'success'
            and type(step['exit_code']) is int and step['exit_code'] == 0,
            f'{job}: wrong workflow or failed step')
    require(log['sha256'] == hashlib.sha256(output).hexdigest() and log['bytes'] == len(output)
            and log['truncated'] is False and log['uri'].endswith(f'/{job}-{n}/step-0.log'),
            f'{job}: wrong output or attempt')
    match = re.fullmatch(r'Some\(Succeeded\) started=\d+ settled_attempts=(\d+) Succeeded\((.+)\)',
                         record['inspect'])
    require(match and json.loads(json.loads(match[2])) == r, f'{job}: conflicting winner')
    settled = int(match[1])
    require(1 <= settled <= n, f'{job}: invalid settlement count')
    return attempt['worker_id'], n


def verify(folder):
    m = manifest_for(folder)
    results = folder / 'results'
    require({p.name for p in results.iterdir()} == {j + '.json' for j in m['ids']},
            'missing or extra receipts')
    workers, retries, last = Counter(), 0, 0
    for job in m['ids']:
        record = json.loads((results / f'{job}.json').read_text())
        worker_id, n = winner(job, record)
        workers[worker_id] += 1
        retries += n - 1
        last = max(last, record['collected'])
    elapsed = last - m['started']
    report(verified=m['count'], workers=workers, retries=retries, seconds=elapsed,
           jobs_per_second=m['count'] / elapsed if elapsed > 0 else None)


def collect(folder, seconds):
    configured()
    ids = manifest_for(folder)['ids']
    end = time.monotonic() + seconds
    pending = [j for j in ids if not (folder / 'results' / f'{j}.json').exists()]
    delay = 1
    while pending:
        states = Counter()
        for job in pending.copy():
            require(time.monotonic() < end, f'timeout: {len(pending)} outstanding')
            try:
                status = call(CI, 'inspect', job, timeout=min(30, end - time.monotonic()))
                match = re.fullmatch(r'Some\((\w+)\) started=\d+ settled_attempts=(\d+) (.+)', status)
                require(match, f'{job}: unexpected inspect output')
                state = match[1]
                states[state] += 1
                require(state not in ('DeadLetter', 'Canceled', 'Failed'), f'{job}: {state}')
                if state != 'Succeeded':
                    continue
                raw = call(CI, 'result', job, timeout=min(30, end - time.monotonic()))
                record = dict(result=json.loads(raw), inspect=status, collected=time.time())
                winner(job, record)
                save(folder / 'results' / f'{job}.json', record, folder / 'winner.tmp')
                pending.remove(job)
                delay = 1
                if len(pending) % 25 == 0:
                    report(remaining=len(pending))
            except sp.SubprocessError:
                states['unavailable'] += 1
                break
        report(remaining=len(pending), states=states)
        if pending:
            time.sleep(max(0, min(delay, end - time.monotonic())))
            delay = min(15, delay * 2)
    verify(folder)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='op', required=True)
    commands.add_parser('ready')
    for op in ('worker', 'submit', 'collect', 'verify'):
        cmd = commands.add_parser(op)
        if op == 'worker':
            cmd.add_argument('name')
        else:
            cmd.add_argument('folder', type=Path)
        if op == 'submit':
            cmd.add_argument('count', type=int, choices=SIZES)
        if op in ('worker', 'collect'):
            cmd.add_argument('--seconds', type=int, default=43200 if op == 'worker' else 3600)
    args = parser.parse_args()
    if getattr(args, 'seconds', 1) <= 0:
        parser.error('positive --seconds required')
    if args.op == 'ready':
        report(ready=True, **ready())
    elif args.op == 'worker':
        for sig in (signal.SIGINT, signal.SIGTERM):
            signal.signal(sig, lambda *_: STOP.set())
        worker(args.name, args.seconds)
    elif args.op == 'submit':
        submit(args.folder, args.count)
    elif args.op == 'collect':
        collect(args.folder, args.seconds)
    else:
        verify(args.folder)


if __name__ == '__main__':
    os.environ['PATH'] = str(Path.home() / '.cargo/bin') + ':' + os.environ['PATH']
    try:
        main()
    except (ValueError, KeyError, TypeError, AttributeError, OSError, sp.SubprocessError) as exc:
        sys.exit(f'lab: {exc}')
