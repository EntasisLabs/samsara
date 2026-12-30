#!/usr/bin/env python3
"""Render a script-free visual review gallery for an asset pipeline graph-status JSON."""
import argparse
import base64
import json
import subprocess
import sys
from html import escape
from pathlib import Path

from status import project
from view import badge, text

PNG_SIG = b'\x89PNG\r\n\x1a\n'


def fetch_artifact(run_id, job_id, dag_attempt, rel_path, *, native_bin=None, workdir=None, artifact_dir=None):
    if native_bin:
        res = subprocess.run(
            [str(native_bin), 'graph-artifact', run_id, job_id, str(dag_attempt), rel_path],
            cwd=workdir or None,
            capture_output=True,
        )
        if res.returncode == 0:
            return res.stdout
    if artifact_dir:
        candidate = (Path(artifact_dir) / rel_path).resolve()
        root = Path(artifact_dir).resolve()
        if root in candidate.parents and candidate.is_file():
            return candidate.read_bytes()
    return None


def render_validation_card(rel_path, raw_bytes):
    try:
        doc = json.loads(raw_bytes.decode('utf-8'))
    except Exception:
        return ''
    if not isinstance(doc, dict) or 'checks' not in doc or 'passed' not in doc:
        return ''
    status_badge = badge('Succeeded' if doc.get('passed') else 'Failed')
    rows = []
    for chk in doc.get('checks', []):
        chk_badge = badge('Succeeded' if chk.get('passed') else 'Failed')
        details = escape(json.dumps(chk.get('details', {}), sort_keys=True))
        rows.append(
            f"<li><b>{escape(str(chk.get('name', 'check')))}</b> {chk_badge} "
            f"<code>{escape(str(chk.get('path', '')))}</code><br><small>{details}</small></li>"
        )
    errs = ''.join(f'<li>{escape(str(e))}</li>' for e in doc.get('errors', []))
    err_block = f'<h4>Errors</h4><ul>{errs}</ul>' if errs else ''
    return (
        f'<section class="card"><h3>Validation report: <code>{escape(rel_path)}</code> {status_badge}</h3>'
        f'<ul>{"".join(rows)}</ul>{err_block}</section>'
    )


def render_review_html(raw, *, native_bin=None, workdir=None, artifact_dir=None):
    proj = project(raw)
    run_id = proj['id']
    css = Path(__file__).with_name('style.css').read_text()
    extra_css = (
        '\n.gallery{display:grid;grid-template-columns:repeat(auto-fit,minmax(280px,1fr));gap:1rem;margin:1rem 0}'
        '\n.card{border:1px solid #444;border-radius:6px;padding:.75rem;margin:.75rem 0}'
        '\n.card img{max-width:100%;height:auto;display:block;border-radius:4px;margin-top:.5rem}'
        '\ntable{width:100%;border-collapse:collapse;margin:.5rem 0}'
        '\nth,td{border:1px solid #444;padding:.35rem .5rem;text-align:left;font-size:.9rem}'
        '\npre{overflow-x:auto;padding:.5rem;border:1px solid #444;border-radius:4px}'
    )

    images_html = []
    reports_html = []
    artifact_rows = []
    review_panels = []
    seen_images = set()
    seen_reports = set()

    for rec in raw.get('progress', {}).get('history', []):
        att = rec.get('attempt', {})
        job_id = att.get('id', '')
        dag_attempt = att.get('number', 1)
        rev = rec.get('review')
        if isinstance(rev, dict):
            mode = rev.get('mode', 'manual')
            status = rev.get('status', 'pending')
            reviewer = rev.get('reviewer') or '—'
            note = rev.get('note') or ''
            cmd_approve = f"native graph-review {run_id} {job_id} approve --reviewer <YOU>"
            cmd_reject = f"native graph-review {run_id} {job_id} reject --reviewer <YOU> --note <REASON>"
            review_panels.append(
                f'<section class="card"><h3>Review gate: <code>{escape(job_id)}</code> '
                f'({escape(str(mode))}) {badge(status)}</h3>'
                f'<p>Reviewer: {escape(str(reviewer))}'
                + (f' · Note: {escape(str(note))}' if note else '')
                + '</p>'
                + (
                    f'<p>Approve or reject this gate:</p><pre>{escape(cmd_approve)}\n{escape(cmd_reject)}</pre>'
                    if status == 'pending' else ''
                )
                + '</section>'
            )
        for item in rec.get('artifacts', []):
            if not isinstance(item, dict) or 'rel_path' not in item:
                continue
            rel = item['rel_path']
            media = item.get('media_type', 'application/octet-stream')
            ref = item.get('reference', {})
            size = ref.get('bytes', 0)
            full_sha = str(ref.get('sha256', ''))
            sha = full_sha[:16]
            artifact_rows.append(
                f'<tr><td>{escape(job_id)} #{dag_attempt}</td><td><code>{escape(rel)}</code></td>'
                f'<td>{escape(media)}</td><td>{size} B</td><td><code>{escape(sha)}</code></td></tr>'
            )
            key = (rel, full_sha)
            if media == 'image/png' and key in seen_images:
                continue
            if media == 'application/json' and key in seen_reports:
                continue
            data = fetch_artifact(
                run_id, job_id, dag_attempt, rel,
                native_bin=native_bin, workdir=workdir, artifact_dir=artifact_dir,
            )
            if not data:
                continue
            if media == 'image/png' and data.startswith(PNG_SIG):
                seen_images.add(key)
                b64 = base64.b64encode(data).decode('ascii')
                images_html.append(
                    f'<figure class="card"><figcaption><b>{escape(job_id)}</b> · '
                    f'<code>{escape(rel)}</code> ({len(data)} B)</figcaption>'
                    f'<img alt="{escape(rel)}" src="data:image/png;base64,{b64}"></figure>'
                )
            elif media == 'application/json':
                card = render_validation_card(rel, data)
                if card:
                    seen_reports.add(key)
                    reports_html.append(card)

    parts = [
        '<!doctype html><html lang="en"><meta charset="utf-8">',
        "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'\">",
        '<meta name="viewport" content="width=device-width, initial-scale=1">',
        f'<title>Visual Review · {escape(run_id)}</title>',
        f'<style>{css}{extra_css}</style><body><main>',
        '<header>SAMSARA · VISUAL REVIEW</header>',
        f'<h1>{text(proj["repo"])} / {text(run_id)} {badge(proj["state"])}</h1>',
        f'<p>Revision <code>{escape(proj["commit"][:12])}</code></p>',
    ]
    if review_panels:
        parts.append('<h2>Review gates</h2>' + ''.join(review_panels))
    if images_html:
        parts.append('<h2>Rendered previews</h2><div class="gallery">' + ''.join(images_html) + '</div>')
    if reports_html:
        parts.append('<h2>Automated validation</h2>' + ''.join(reports_html))
    if artifact_rows:
        parts.append(
            '<h2>Published artifacts</h2><table><thead><tr>'
            '<th>Job</th><th>Path</th><th>Media type</th><th>Size</th><th>SHA-256</th>'
            f'</tr></thead><tbody>{"".join(artifact_rows)}</tbody></table>'
        )
    parts.append('</main></body></html>')
    return ''.join(parts)


def main():
    p = argparse.ArgumentParser(description='Render a visual review HTML gallery from graph-status JSON.')
    p.add_argument('status', help='Path to graph-status JSON, or - for stdin')
    p.add_argument('--workdir', help='Samsara native working directory')
    p.add_argument('--native-bin', help='Path to samsara native binary')
    p.add_argument('--artifact-dir', help='Fallback directory containing artifact files')
    p.add_argument('--out', help='Write HTML to this path instead of stdout')
    args = p.parse_args()
    raw = json.load(sys.stdin) if args.status == '-' else json.loads(Path(args.status).read_text())
    html = render_review_html(
        raw, native_bin=args.native_bin, workdir=args.workdir, artifact_dir=args.artifact_dir
    )
    if args.out:
        Path(args.out).write_text(html)
    else:
        sys.stdout.write(html)


if __name__ == '__main__':
    main()
