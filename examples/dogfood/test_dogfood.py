"""Offline integration test: real Git, native queue, two local agents and Cargo."""
import json
import os
from pathlib import Path
import runpy
import subprocess as sp
import tempfile
import unittest
from unittest.mock import patch

import dogfood as d


class Dogfood(unittest.TestCase):
    def setUp(self):
        target = Path(__file__).resolve().parents[2] / 'target'
        self.native = target / 'debug/native'
        work = tempfile.TemporaryDirectory(dir=target)
        state = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.addCleanup(state.cleanup)
        self.work = Path(work.name)
        self.root = Path(state.name).resolve()
        self.src = self.work / 'source'
        self.src.mkdir()
        d.git(self.src, 'init', '-q')
        (self.src / 'src').mkdir()
        (self.src / 'src/lib.rs').write_text('#[test] fn smoke() { assert!(true); }')
        (self.src / 'Cargo.toml').write_text('[package]\nname="tiny"\nversion="0.1.0"\nedition="2021"\n')
        (self.src / 'Cargo.lock').write_text('version = 4\n[[package]]\nname="tiny"\nversion="0.1.0"\n')
        d.git(self.src, 'add', '.')
        d.git(self.src, 'commit', '-qm', 'tiny')
        parent = d.git(self.src, 'rev-parse', 'HEAD')
        pins = patch.dict(d.PINS, tiny=('tiny', parent, []))
        pins.start()
        self.addCleanup(pins.stop)
        (self.src / 'Cargo.toml').write_text('dirty')
        self.cargo = Path(sp.check_output(['rustup', 'which', 'cargo'], text=True).strip())
        d.worker(self.work / 'tools', self.cargo, self.work)
        self.slot = self.work / 'tools/slot.json'

    def prepare(self, name):
        state = self.root / name
        oid = d.prepare(state, 'tiny', self.src, self.slot, self.slot, self.work / name)
        return state, oid

    def run_graph(self, state, oid):
        env = os.environ.copy()
        env.pop('SAMSARA_SURREAL_CONFIG', None)

        def cli(*args):
            return sp.check_output([self.native, *args], cwd=state, env=env, timeout=60).decode().strip()
        run = cli('graph-submit', 'tiny', oid, '2')
        cli('graph-local', 'coordinator', *d.ROUTES.values())
        return run

    def test_snapshot(self):
        state, oid = self.prepare('first')
        self.assertEqual(oid, self.prepare('second')[1])
        self.assertEqual((self.src / 'Cargo.toml').read_text(), 'dirty')
        self.assertFalse((self.src / d.FLOW).exists())
        with self.assertRaises(FileExistsError):
            self.prepare('first')
        self.assertEqual(json.loads((state / 'manifest.json').read_bytes())['commit'], oid)

    def check_mcp(self, state, run, oid, failed):
        # Use the same read-only stdio client as the shared adapter tests.
        mcp = runpy.run_path(str(Path(__file__).resolve().parents[2] / 'mcp/test_local.py'))
        client = mcp['Local']()
        client.state = state
        reply, = client.client(mcp['call']('status', run_id=run, include_failures=True))
        data = client.data(reply)
        self.assertEqual((data['run_id'], data['repo'], data['oid']), (run, 'tiny', oid))
        self.assertFalse(data['truncated'])
        if failed:
            self.assertIn(data['state'], ('Failed', 'DeadLetter'))
            failure, = data['failures']
            self.assertEqual((failure['job'], failure['reason']), ('test', 'Failed'))
            self.assertGreater(failure['exit'], 0)
        else:
            self.assertEqual((data['state'], data['failures']), ('Succeeded', []))

    @patch.dict(os.environ)
    def test_failure_retry_and_evidence(self):
        os.environ.pop('SAMSARA_SURREAL_CONFIG', None)
        lib = self.src / 'src/lib.rs'
        lib.write_text('#[test] fn broken() { panic!(); }')
        d.git(self.src, 'commit', '-qm', 'broken', '--', 'src/lib.rs')
        with patch.dict(d.PINS, tiny=('tiny', d.git(self.src, 'rev-parse', 'HEAD'), [])):
            state, oid = self.prepare('bad')
            run = self.run_graph(state, oid)
            self.check_mcp(state, run, oid, failed=True)
            with self.assertRaisesRegex(ValueError, 'inspect'):
                d.verify(state, self.native, run, state / 'failed')
            history = json.loads((state / 'failed/status.json').read_bytes())['progress']['history']
            self.assertEqual({r['attempt']['id']: r['state'] for r in history},
                             {'build': 'Succeeded', 'test': 'Failed'})
        state, oid = self.prepare('retry')
        run = self.run_graph(state, oid)
        self.check_mcp(state, run, oid, failed=False)
        d.verify(state, self.native, run, state / 'evidence')
        self.assertTrue((state / 'evidence/verified.json').exists())
        with patch.dict(d.ROUTES, test='r2terra'):
            with self.assertRaisesRegex(ValueError, 'route'):
                d.verify(state, self.native, run, state / 'misrouted')
        original = sp.check_output

        def corrupt(args, **kwargs):
            data = original(args, **kwargs)
            return b'x' + data[1:] if args[1] == 'graph-log' else data

        with patch.object(sp, 'check_output', corrupt):
            with self.assertRaisesRegex(ValueError, 'invalid log'):
                d.verify(state, self.native, run, state / 'tampered')

    @unittest.skipUnless(os.environ.get('DOGFOOD_REAL') == '1', 'opt-in local repositories')
    @patch.dict(os.environ)
    def test_real_submissions(self):
        os.environ.pop('SAMSARA_SURREAL_CONFIG', None)
        host = next(line.split()[1] for line in sp.check_output(['rustc', '-vV'], text=True).splitlines()
                    if line.startswith('host:'))
        d.worker(self.work / 'cached', self.cargo, Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo')))
        slot = self.work / 'cached/slot.json'
        for repo in ('grapheme', 'stasis', 'samsara'):
            with self.subTest(repo=repo):
                state = self.root / repo
                dest = self.work / repo
                oid = d.prepare(state, repo, None, slot, slot, dest)
                sp.run([self.work / 'cached/frozen-cargo', 'metadata', '--frozen', '--format-version',
                        '1', '--filter-platform', host], cwd=dest, env={'HOME': str(self.work)},
                       stdout=sp.DEVNULL, check=True)
                run = sp.check_output([self.native, 'graph-submit', repo, oid, '2'], cwd=state, text=True).strip()
                status = json.loads(sp.check_output([self.native, 'graph-status', run], cwd=state))
                d.check_plan(state, status, json.loads((state / 'manifest.json').read_bytes()))
                print(repo, oid, run, status['state'], flush=True)


if __name__ == '__main__':
    unittest.main()
