"""Exercise the native binary with disposable, pinned operator and Git state."""
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess as sp
import tempfile
import time
import unittest


NATIVE = Path(__file__).resolve().parents[1] / 'target/debug/native'
LOCAL = ['graph-local', 'coordinator', 'one', 'two']


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write(path, data):
    path.write_text(json.dumps(data))


class Fleet(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()
        self.repo = self.root / 'repo'
        self.repo.mkdir()
        packages = self.root / 'packages'
        packages.mkdir()
        self.package = packages / 'fixture.json'
        operations = []
        tools = {}
        for name, tool, args in [('show', 'echo', ['one argument; $HOME']),
                                 ('reject', 'false', []), ('pause', 'sleep', ['3'])]:
            path = Path(shutil.which(tool))
            tools[tool] = dict(path=str(path), sha256=sha(path))
            operations.append(dict(name=name, tool=tool, parameters=[], args=args))
        pin = dict(id='fixture', version='1.0.0')
        write(self.package, dict(sdk=1, **pin, operations=operations))
        write(packages / 'catalog.json', dict(sdk=1, packages=[dict(**pin, sha256=sha(self.package))]))
        machine = platform.machine()
        system = platform.system()
        slot = dict(os='macos' if system == 'Darwin' else system.lower(),
                    arch='aarch64' if machine == 'arm64' else machine, idle=True)
        self.workers = dict(one=dict(**slot, tools=tools), two=dict(**slot, tools={'echo': tools['echo']}))
        write(self.root / 'workers.json', self.workers)
        self.checks = ['fixture/' + op['name'] for op in operations]
        self.env = dict(os.environ)
        self.env.pop('SAMSARA_SURREAL_CONFIG', None)

    def cli(self, *args, fails=False):
        out = sp.run([NATIVE, *args], cwd=self.root, env=self.env, text=True,
                     capture_output=True, timeout=30)
        self.assertEqual(out.returncode != 0, fails, out.stderr)
        return out.stdout.strip()

    def submit(self, jobs, fails=False):
        def git(*args):
            return sp.check_output(['git', '-c', 'user.name=CI', '-c', 'user.email=test@example.org',
                                    '-c', 'core.hooksPath=/dev/null', *args], cwd=self.repo, text=True).strip()
        git('init', '-q')
        (self.repo / 'ci.gr').write_text('pipeline CI {\n' + jobs + '\n}')
        git('add', '.')
        git('commit', '-qm', 'fixture')
        oid = git('rev-parse', 'HEAD')
        write(self.root / 'registry.json', [dict(id='repo', root=str(self.repo), commit=oid,
                                                 workflow='ci.gr', checks=self.checks)])
        self.run_id = self.cli('graph-submit', 'repo', oid, '2', fails=fails)

    def status(self):
        return json.loads(self.cli('graph-status', self.run_id))

    def test_shared_operation_evidence(self):
        self.submit('job "a" { step show() step show() } job "b" { step show() }')
        self.cli(*LOCAL)
        status = self.status()
        self.assertEqual(status['state'], 'Succeeded', status)
        history = status['progress']['history']
        self.assertEqual({row['worker'] for row in history}, {'one', 'two'})
        paths = set()
        for row in history:
            job = row['attempt']['id']
            checks = ['show', 'show-2'] if job == 'a' else ['show']
            self.assertEqual([s['check'] for s in row['steps']], checks)
            for step in row['steps']:
                args = self.run_id, job, '1', step['check']
                self.assertEqual(self.cli('graph-log', *args), 'one argument; $HOME')
                result = json.loads(self.cli('graph-result', *args))
                self.assertEqual((result['attempt'], result['check']), (row['attempt'], step['check']))
                paths.add(step['result_ref']['path'])
        self.assertEqual(len(paths), 3)

    def test_retry_and_failure_edges(self):
        self.submit('''job "bad" { max_attempts 2 step reject() }
                       job "skip" { needs "bad" step show() }
                       job "report" { needs "bad" when failure step show() }''')
        self.cli(*LOCAL)
        status = self.status()
        self.assertNotEqual(status['state'], 'Succeeded')
        self.assertEqual(status['progress']['skipped'], ['skip'])
        self.assertEqual([(r['attempt']['number'], r['worker'], r['state'])
                          for r in status['progress']['history']],
                         [(1, 'one', 'Failed'), (2, 'one', 'Failed'), (1, 'two', 'Succeeded')])

    def test_incompatible_no_reservation(self):
        self.workers['one']['tools']['false']['sha256'] = '0' * 64
        write(self.root / 'workers.json', self.workers)
        self.submit('job "bad" { step reject() }')
        self.cli(*LOCAL)
        status = self.status()
        self.assertIn('no compatible worker', status['error'])
        self.assertFalse(status['progress']['history'])

    def test_reject_unapproved(self):
        self.checks.remove('fixture/show')
        self.submit('job "a" { step show() }', fails=True)

    def test_wrong_package_same_operation(self):
        self.checks = ['other/show']
        self.submit('job "a" { step show() }', fails=True)

    def test_reject_workflow_argv(self):
        self.submit('job "a" { step show(command: "exit 1") }', fails=True)

    def test_inventory_drift(self):
        self.submit('job "a" { step show() }')
        self.workers['one']['idle'] = False
        write(self.root / 'workers.json', self.workers)
        self.cli(*LOCAL)
        status = self.status()
        self.assertIn('drift', status['error'])
        self.assertFalse(status['progress']['history'])

    def test_reject_writable_package(self):
        self.package.chmod(0o666)
        self.submit('job "a" { step show() }', fails=True)

    def test_pin_drift(self):
        self.submit('job "a" { step show() }')
        self.package.write_bytes(self.package.read_bytes() + b' ')
        self.cli(*LOCAL)
        status = self.status()
        self.assertIn('sha256', status['error'])
        self.assertFalse(status['progress']['history'])

    def running(self):
        self.submit('job "slow" { max_attempts 2 step pause() } job "next" { needs "slow" step show() }')
        proc = sp.Popen([NATIVE, *LOCAL], cwd=self.root, env=self.env, stdout=sp.DEVNULL)
        self.addCleanup(proc.wait, timeout=15)
        for _ in range(200):
            if list(self.root.glob('slot-*/pid')):
                return proc
            time.sleep(.05)
        self.fail('worker did not launch')

    def test_cancel(self):
        proc = self.running()
        self.cli('graph-cancel', self.run_id)
        proc.wait(timeout=15)
        status = self.status()
        self.assertEqual(status['state'], 'Canceled')
        self.assertEqual([r['state'] for r in status['progress']['history']], ['Cancelled'])

    def test_recovery(self):
        proc = self.running()
        before = self.status()
        proc.kill()
        proc.wait(timeout=10)
        for _ in range(45):
            time.sleep(2)
            self.cli(*LOCAL)
            after = self.status()
            if after['epoch'] > before['epoch']:
                break
        self.assertEqual(after['state'], 'Succeeded', after)
        self.assertEqual(after['submission'], before['submission'])
        self.assertEqual([r['state'] for r in after['progress']['history']],
                         ['Interrupted', 'Succeeded', 'Succeeded'])


if __name__ == '__main__':
    unittest.main()
