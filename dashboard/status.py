"""Project graph-status JSON onto a small, path-free public schema."""
import json
import re
import sys
from datetime import datetime, timezone
from graphlib import TopologicalSorter


def require(ok):
    if not ok:
        raise ValueError('invalid status')


def label(value):
    require(re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}', value))
    require(not re.search(r'(?i)^(gh[pousr]_|github_pat_|AKIA|ASIA|sk-|xox.-|glpat-)', value))
    return value


def number(value):
    require(type(value) is int and 0 <= value < 2**53)
    return value


def error(value):
    if value is None:
        return None
    if value in (
        'graph failed',
        'job cancelled',
        'awaiting review',
        'lease expired; recovered as retryable failure',
    ):
        return value
    return 'error (detail withheld)'


def timestamp(value):
    if value is not None:
        normalized = re.sub(r'(\.\d{6})\d+', r'\1', value.replace('Z', '+00:00'))
        date = datetime.fromisoformat(normalized)
        require(date.tzinfo is not None)
        return date.astimezone(timezone.utc).isoformat(timespec='microseconds')


def refs(obj):
    items = obj.get('artifacts')
    return len(items) if isinstance(items, list) else None


def reference(obj, key):
    return isinstance(obj, dict) and isinstance(obj.get(key), str) and bool(obj[key])


def step(s):
    code = s['exit']
    require(code is None or type(code) is int and -(2**31) <= code < 2**31)
    immutable_log = reference(s.get('log_ref'), 'uri')
    cache = s.get('cache')
    return dict(check=label(s['check']), exit=code, elapsed_ms=number(s['elapsed_ms']),
                log_ref=immutable_log or bool(s.get('log')), immutable_log_ref=immutable_log,
                result_ref=reference(s.get('result_ref'), 'path'), artifacts=refs(s),
                cache=cache if cache in ('hit', 'miss', 'error') else None)


def native(a):
    duration = a['duration_ms']
    return dict(number=number(a['attempt_number']), worker=label(a['worker_id']),
                outcome=label(a['outcome']), error=error(a['error_message']),
                start=timestamp(a['started_at']), end=timestamp(a['finished_at']),
                duration_ms=None if duration is None else number(duration))


def review_info(obj):
    rev = obj.get('review')
    if not isinstance(rev, dict):
        return None
    mode = rev.get('mode')
    status = rev.get('status')
    if mode not in ('visual', 'manual') or status not in ('pending', 'approved', 'rejected'):
        return None
    reviewer = rev.get('reviewer')
    safe_reviewer = None
    if isinstance(reviewer, str) and reviewer:
        try:
            safe_reviewer = label(reviewer)
        except ValueError:
            safe_reviewer = None
    return dict(mode=mode, status=status, reviewer=safe_reviewer)


def project(data):
    sub, progress = data['submission'], data['progress']
    require(re.fullmatch('[0-9a-f]{40}([0-9a-f]{24})?', sub['commit']))
    specs = sub['plan']['jobs']
    require(isinstance(specs, list) and 1 <= len(specs) <= 64)
    jobs = {}
    for spec in specs:
        key = label(spec['id'])
        require(key not in jobs and isinstance(spec['needs'], list))
        needs = list(map(label, spec['needs']))
        require(len(set(needs)) == len(needs))
        jobs[key] = dict(id=key, needs=needs, limit=number(spec['max_attempts']),
                         condition=label(sub['conditions'].get(key, 'success')),
                         state='Not started', attempts=[])

    sorter = TopologicalSorter({key: j['needs'] for key, j in jobs.items()})
    sorter.prepare()
    layers = []
    while sorter.is_active():
        ready = sorter.get_ready()
        layers.append([jobs[key] for key in ready])
        sorter.done(*ready)

    for key in progress['skipped']:
        jobs[key]['state'] = 'Skipped'
    for key, current in progress['snapshot']['jobs'].items():
        require(jobs[key]['state'] != 'Skipped')
        if 'Running' in current:
            jobs[key]['state'] = 'Running'
        elif 'AwaitingReview' in current:
            jobs[key]['state'] = 'AwaitingReview'
        else:
            jobs[key]['state'] = label(current['Finished'][1])
    for record in progress['history']:
        attempt = record['attempt']
        jobs[attempt['id']]['attempts'].append(dict(
            number=number(attempt['number']), worker=label(record['worker']),
            native=number(record['native_attempt']), state=label(record['state']),
            steps=list(map(step, record['steps'])), artifacts=refs(record),
            review=review_info(record)))

    attempts = list(map(native, data['attempts']))
    start = min((a['start'] for a in attempts if a['start']), default=None)
    end = max((a['end'] for a in attempts if a['end']), default=None)
    state = label(data['state'])
    span = None
    if start and end and state in ('Succeeded', 'Failed', 'DeadLetter', 'Canceled'):
        span = (datetime.fromisoformat(end) - datetime.fromisoformat(start)).total_seconds()
        require(span >= 0)
    return dict(id=label(data['id']), state=state, repo=label(sub['repo']), commit=sub['commit'],
                epoch=number(data['epoch']), worker=label(data['worker']) if data['worker'] else None,
                limit=number(sub['limit']), error=error(data['error']), artifacts=refs(data),
                attempts=attempts, start=start, span_seconds=span, layers=layers)


def load(paths):
    runs = []
    for path in paths:
        if path == '-':
            raw = sys.stdin.buffer.read(8388609)
        else:
            with open(path, 'rb') as f:
                raw = f.read(8388609)
        require(len(raw) <= 8388608)
        runs.append(project(json.loads(raw)))
    require(len({r['id'] for r in runs}) == len(runs))
    return sorted(runs, key=lambda r: r['start'] or '', reverse=True)
