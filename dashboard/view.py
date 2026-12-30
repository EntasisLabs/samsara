"""Script-free view of projected statuses. Fragment targets use numeric indices."""
from html import escape
from pathlib import Path


def text(value):
    return escape(str(value)) if value is not None else '—'


def badge(state):
    tone = 'neutral'
    if state in ('Succeeded', 'approved'):
        tone = 'good'
    elif state in ('Failed', 'DeadLetter', 'FatalFailure', 'TimedOut', 'LogLimit', 'rejected'):
        tone = 'bad'
    elif state in ('Running', 'AwaitingReview', 'Interrupted', 'RetryableFailure', 'pending'):
        tone = 'warn'
    return f'<b class="{tone}">{text(state)}</b>'


def artifacts(obj):
    count = obj['artifacts']
    return 'artifacts: ' + ('unreported' if count is None else text(count))


def span(run):
    seconds = run['span_seconds']
    return 'span unknown' if seconds is None else f'{seconds:.3f} s span'


def native(a):
    duration = '' if a['duration_ms'] is None else f" · {a['duration_ms']} ms"
    return (f"<p>#{a['number']} {text(a['worker'])} {badge(a['outcome'])} "
            f"{text(a['error'] or '')}<small>{text(a['start'])} → {text(a['end'])}{duration}</small></p>")


def attempt(a):
    rows = []
    for s in a['steps']:
        log = 'log ref' if s['log_ref'] else 'no log ref'
        if s['immutable_log_ref']:
            log = 'immutable log ref'
        elif s['log_ref']:
            log = 'workspace log ref only'
        result = 'immutable result ref' if s['result_ref'] else 'no result ref'
        cache = s['cache'] or 'unreported'
        rows.append(f"<li>{text(s['check'])} · exit {text(s['exit'])} · {s['elapsed_ms']} ms"
                    f" · {log} · {result} · cache: {cache} · {artifacts(s)}</li>")
    rev = a.get('review')
    rev_html = ''
    if rev:
        who = f" by {text(rev['reviewer'])}" if rev.get('reviewer') else ''
        rev_html = f" · {text(rev['mode'])} review: {badge(rev['status'])}{who}"
    return (f"<p>#{a['number']} {badge(a['state'])} {text(a['worker'])} · native #{a['native']}"
            f" · {artifacts(a)}{rev_html}</p><ul>{''.join(rows)}</ul>")


def graph(run, index):
    jobs = [j for layer in run['layers'] for j in layer]
    ids = {job['id']: f'r{index}j{n}' for n, job in enumerate(jobs)}
    columns, records = [], []
    for n, layer in enumerate(run['layers'], 1):
        cards = []
        for j in layer:
            key = ids[j['id']]
            title = text(j['id'])
            parents = ', '.join(f'<a href="#{ids[p]}">{text(p)}</a>' for p in j['needs'])
            count = f"{len(j['attempts'])}/{j['limit']} attempts"
            cards.append(f'<div id="{key}"><a href="#{key}log">{title}</a> {badge(j["state"])}'
                         f'<small>{text(j["condition"])} · {count}</small>← {parents or "start"}</div>')
            history = ''.join(map(attempt, j['attempts'])) or 'No attempts recorded'
            records.append(f'<section id="{key}log"><a href="#{key}">↑ {title}</a> '
                           f'{badge(j["state"])}{history}</section>')
        columns.append(f'<aside>LEVEL {n}{"".join(cards)}</aside>')
    return f'<nav>{"".join(columns)}</nav><h3>Job attempts</h3>{"".join(records)}'


def render(runs):
    css = Path(__file__).with_name('style.css').read_text()
    page = ['''<!doctype html><html lang="en"><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Graph history</title>''', f'<style>{css}</style><body><main id="top">',
            f'<header>GRAPHEME / STASIS · OFFLINE</header><h1>Graph history · {len(runs)}</h1>',
            '<p>Newest recorded start first · UTC · missing starts last. Select a run to inspect.</p>']
    for i, r in enumerate(runs):
        workers = {a['worker'] for layer in r['layers'] for j in layer for a in j['attempts']}
        workers.update(a['worker'] for a in r['attempts'])
        if r['worker']:
            workers.add(r['worker'])
        page.append(f'''<details {'open' if not i else ''}><summary>
{text(r['repo'])} / {text(r['id'])} {badge(r['state'])} · {span(r)}
<small>{text(r['start'])} · {text(r['commit'][:12])} · {len(workers)} workers</small></summary>
<article>Revision {text(r['commit'])}<p>Epoch {r['epoch']} · concurrency {r['limit']} ·
lease owner {text(r['worker'])} · {artifacts(r)}</p>
Last error (may predate recovery): {text(r['error'])}
<h3>Native attempts</h3>{''.join(map(native, r['attempts'])) or 'None recorded'}
<h3>Dependencies</h3>Names jump to attempts · ← links to prerequisites
{graph(r, i)}<a href="#top">↑ History</a></article></details>''')
    page.append('<p>Recorded times only. References do not verify stored files. Cache hits never skip checks.</p></main></body></html>')
    return ''.join(page)
