import json
from html.parser import HTMLParser
from pathlib import Path
import subprocess
import tempfile
import shutil
import sys
import unittest

from status import load, project
from view import render

HERE = Path(__file__).resolve().parent
FILES = sorted((HERE / 'samples').glob('*.json'))


def cli(raw, mode):
    return subprocess.run([sys.executable, '-B', HERE / 'medousa.py', '--format', mode, '-'],
                          input=json.dumps(raw), capture_output=True, text=True)


class Links(HTMLParser):
    def __init__(self):
        super().__init__()
        self.ids = []
        self.links = []

    def handle_starttag(self, tag, attrs):
        for name, value in attrs:
            if name == 'id':
                self.ids.append(value)
            if name == 'href':
                self.links.append(value)


class Dashboard(unittest.TestCase):
    def setUp(self):
        self.raw = json.loads(FILES[0].read_text())

    def test_history(self):
        fail, success, cancel = load(FILES)
        self.assertEqual([fail['state'], success['state'], cancel['state']],
                         ['DeadLetter', 'Succeeded', 'Canceled'])
        self.assertEqual(success['span_seconds'], 38.331067)
        self.assertIn('lease expired', success['error'])
        slow = success['layers'][1][0]
        self.assertEqual(slow['needs'], ['gate'])
        self.assertEqual([(a['worker'], a['state']) for a in slow['attempts']],
                         [('g64225-old', 'Interrupted'), ('g64225-new15', 'Succeeded')])
        self.assertEqual(fail['layers'][1][0]['state'], 'Skipped')
        self.assertIsNone(cancel['span_seconds'])
        self.assertEqual(cancel['layers'][0][-1]['state'], 'Not started')
        self.assertEqual(render([fail]).count('exit 101'), 2)

    def test_artifact_contract_and_navigation(self):
        payload = json.loads(cli(self.raw, 'artifact').stdout)
        self.assertEqual(payload['action'], 'artifacts.write')
        self.assertEqual(payload['presentation'], 'panel')
        self.assertEqual(payload['content'], render([project(self.raw)]))
        html = render(load(FILES))
        self.assertIn("default-src 'none'", html)
        self.assertNotIn('<script', html)
        links = Links()
        links.feed(html)
        self.assertEqual(len(links.ids), len(set(links.ids)))
        self.assertGreater(len(links.links), 22)
        self.assertTrue(all(link in {'#'+k for k in links.ids} for link in links.links))

    def test_privacy(self):
        secret = '</style><script>SECRET</script> /tmp/token'
        self.raw['error'] = secret
        self.raw['submission']['plan']['source'] = secret
        self.raw['attempts'][0].update(diagnostics=secret, error_message=secret)
        record = self.raw['progress']['history'][0]
        record.update(dir=secret, artifacts=[secret])
        record['steps'][0].update(log=secret, artifacts=[])
        for mode in ('html', 'report', 'artifact'):
            result = cli(self.raw, mode)
            self.assertEqual(result.returncode, 0)
            self.assertNotIn('SECRET', result.stdout + result.stderr)
            self.assertIn('detail withheld', result.stdout)
        report = json.loads(cli(self.raw, 'report').stdout)
        self.assertEqual(report['schema'], 'ci.graph-history/1')
        run = report['runs'][0]
        self.assertIsNone(run['artifacts'])
        attempt = run['layers'][0][0]['attempts'][0]
        self.assertEqual(attempt['artifacts'], 1)
        self.assertEqual(attempt['steps'][0]['artifacts'], 0)

    def test_step_evidence(self):
        raw = self.raw['progress']['history'][0]['steps'][0]

        def step():
            report = json.loads(cli(self.raw, 'report').stdout)
            return report['runs'][0]['layers'][0][0]['attempts'][0]['steps'][0]

        legacy = step()
        self.assertTrue(legacy['log_ref'])
        self.assertFalse(legacy['immutable_log_ref'] or legacy['result_ref'])
        self.assertIsNone(legacy['cache'])
        secret = '/private/SECRET'
        raw.update(log=None, log_ref=dict(uri=secret, contents=secret),
                   result_ref=dict(path=secret, sha256=secret), cache=secret)
        for mode in ('html', 'report', 'artifact'):
            result = cli(self.raw, mode)
            self.assertEqual(result.returncode, 0)
            self.assertNotIn('SECRET', result.stdout + result.stderr)
        self.assertIsNone(step()['cache'])
        for cache in ('hit', 'miss', 'error'):
            raw['cache'] = cache
            projected = step()
            self.assertTrue(projected['immutable_log_ref'] and projected['result_ref'])
            self.assertEqual(projected['cache'], cache)
            html = cli(self.raw, 'html').stdout
            self.assertIn('immutable log ref · immutable result ref · cache: ' + cache, html)

    def test_invalid(self):
        for bad in ['<img src=x>', 'ghp_SECRET', '/tmp/root', 'bad\nworker']:
            self.raw['worker'] = bad
            result = cli(self.raw, 'html')
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(result.stdout)
            self.assertNotIn(bad, result.stderr)
        with self.assertRaises(ValueError):
            load(FILES * 2)

    def test_bad_edges(self):
        for target in ('slow', 'dangling'):
            self.raw['submission']['plan']['jobs'][0]['needs'] = [target]
            self.assertNotEqual(cli(self.raw, 'report').returncode, 0)

    def test_demo_only_calls_status_on_private_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            shutil.copytree(HERE, root / 'dashboard')
            db = root / 'jobs.db'
            db.write_text('original')
            ci = root / 'ci'
            ci.write_text('''#!/bin/sh
set -eu
test "$1" = graph-status
test -z "${SAMSARA_SURREAL_CONFIG+x}"
test "$(cat "$CI_STATE/jobs.db")" = original
echo touched > "$CI_STATE/jobs.db"
cat "dashboard/samples/$2.json"
''')
            ci.chmod(0o700)
            demo = root / 'dashboard/demo'
            actual = subprocess.check_output(['env', 'SAMSARA_SURREAL_CONFIG=/unused', demo, root, 'job-1'], text=True)
            self.assertEqual(actual, render([project(self.raw)]) + '\n')
            self.assertEqual(db.read_text(), 'original')
            self.assertEqual(list(root.glob('*.json')), [])

    def test_running(self):
        self.raw.update(state='Running', worker='next', attempts=[])
        self.raw['progress'] = dict(snapshot={'jobs': {'gate': {'Running': 1}}}, skipped=[], history=[])
        run = project(self.raw)
        self.assertEqual(run['layers'][0][0]['state'], 'Running')
        self.assertIsNone(run['span_seconds'])
        self.assertIn('lease owner next', render([run]))


if __name__ == '__main__':
    unittest.main()
