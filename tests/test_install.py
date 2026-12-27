"""Temp-only packaging tests; shell fixtures, NOT a live CLI, MCP or fleet."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]


class InstallTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix='Samsara test ')
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name).resolve()
        self.prefix = self.base / 'new prefix'
        self.state = self.base / 'private state'
        self.state.mkdir(mode=0o700)
        self.bins = self.base / 'prebuilt pair'
        self.bins.mkdir()
        for name, text in {
            'samsara': 'exec "${0%/*}/native" "$@"',
            'native': '''[ "$#" = 3 ] && [ "$1" = --json ] && [ "$2" = status ] && [ "$3" = RUN ] || exit 2
printf '%s\\n' '{"version":1,"ok":true,"data":{"id":"RUN"}}' ''',
        }.items():
            path = self.bins / name
            path.write_text('#!/bin/sh\n' + text + '\n')
            path.chmod(0o700)

    def invoke(self, *argv, mask=0o077, state=None, success=True):
        result = subprocess.run(argv, cwd=self.base, text=True, capture_output=True, umask=mask,
                                env=dict(os.environ, CI_STATE=str(state or self.state),
                                         PATH=f'{self.prefix}/bin:' + os.environ['PATH']))
        self.assertEqual(result.returncode, 0 if success else 1, result)
        return result.stdout if success else result.stderr

    def install(self, *extra, root=ROOT, success=True):
        return self.invoke(sys.executable, root / 'packaging/install.py', '--bin-dir', self.bins,
                           '--prefix', self.prefix, *extra, success=success, mask=0o022)

    def test_movable_fixture(self):
        self.install()
        shutil.rmtree(self.bins)
        self.prefix = self.prefix.rename(self.base / 'relocated package')
        self.assertEqual(self.prefix.stat().st_mode & 0o777, 0o700)
        payload = self.invoke('samsara', '--json', 'status', 'RUN')
        self.assertEqual(json.loads(payload)['data']['id'], 'RUN')
        share = self.prefix / 'share/samsara'
        self.assertFalse((share / 'mcp').exists())
        for rel in ['skills/samsara-ci/SKILL.md', 'skills/samsara-ci/scripts/summary.py', 'LICENSE']:
            self.assertEqual((share / rel).read_bytes(), (ROOT / rel).read_bytes())
        self.assertIn('OK', self.invoke('samsara-preflight', '--min-free-mib', '1'))
        self.assertEqual(list(self.state.iterdir()), [])

    def test_optional_mcp_fixture(self):
        tree = self.base / 'fixture checkout'
        for folder in ('packaging', 'skills'):
            shutil.copytree(ROOT / folder, tree / folder)
        shutil.copy(ROOT / 'LICENSE', tree)
        self.assertIn('samsara_mcp.py', self.install('--with-mcp', root=tree, success=False))
        self.assertFalse(self.prefix.exists())
        adapter = tree / 'mcp/samsara_mcp.py'
        adapter.parent.mkdir()
        adapter.write_text('# fixture only\n')
        self.install('--with-mcp', root=tree)
        self.assertEqual((self.prefix / 'share/samsara/mcp/samsara_mcp.py').read_bytes(), adapter.read_bytes())

    def release(self, dest, success=True):
        return self.invoke(sys.executable, ROOT / 'packaging/install.py', '--bin-dir', self.bins,
                           '--release-dir', dest, success=success, mask=0o022)

    def test_private_repeatable_release(self):
        (self.bins / 'secret').write_text('not a release file')
        other = self.base / 'second'
        self.release(self.prefix)
        os.utime(self.bins / 'native', (100, 100))
        self.release(other)
        self.release(self.prefix, success=False)
        self.assertEqual(self.prefix.stat().st_mode & 0o777, 0o700)
        archive = self.prefix / 'samsara.tar.gz'
        sums = self.prefix / 'SHA256SUMS'
        for path in (archive, sums):
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(path.read_bytes(), (other / path.name).read_bytes())
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        self.assertEqual(sums.read_text(), f'{digest}  samsara.tar.gz\n')
        with tarfile.open(archive) as tar:
            self.assertEqual({m.name for m in tar if m.isfile()}, {
                'samsara/bin/native', 'samsara/bin/samsara', 'samsara/bin/samsara-preflight',
                'samsara/share/samsara/LICENSE', 'samsara/share/samsara/mcp/samsara_mcp.py',
                'samsara/share/samsara/skills/samsara-ci/SKILL.md',
                'samsara/share/samsara/skills/samsara-ci/scripts/summary.py',
            })
            for member in tar:
                self.assertTrue(member.isfile() or member.isdir())
                self.assertEqual(member.mode & 0o077, 0)
                self.assertEqual(member.mtime, 0)

    def test_release_failure_cleanup(self):
        (self.bins / 'native').unlink()
        self.release(self.prefix, success=False)
        self.assertFalse(self.prefix.exists())

    def test_no_clobber(self):
        self.prefix.symlink_to(self.state)
        self.install(success=False)
        self.assertTrue(self.prefix.is_symlink())
        self.assertFalse(any(self.state.iterdir()))
        self.prefix.unlink()
        self.install()
        old = self.prefix / 'bin/native'
        old.write_text('preserve me')
        self.install(success=False)
        self.assertEqual(old.read_text(), 'preserve me')

    def test_bad_source_never_creates_prefix(self):
        native = self.bins / 'native'
        native.chmod(0o600)
        self.install(success=False)
        native.unlink()
        self.install(success=False)
        native.symlink_to(self.bins / 'samsara')
        self.install(success=False)
        self.assertFalse(self.prefix.exists())

    def test_preflight_does_not_repair_or_invoke(self):
        (self.bins / 'samsara').write_text('#!/bin/sh\ntouch "$CI_STATE/ran"\n')
        self.install()
        check = 'samsara-preflight'
        missing = self.base / 'missing'
        self.assertIn('mkdir', self.invoke(check, state=missing, success=False))
        self.assertFalse(missing.exists())
        self.assertIn('absolute', self.invoke(check, state='relative', success=False))
        link = self.base / 'link'
        link.symlink_to(self.state)
        self.assertIn('0700', self.invoke(check, state=link, success=False))
        self.state.chmod(0o755)
        errors = self.invoke(check, mask=0o022, success=False)
        self.assertIn('0700', errors)
        self.assertIn('umask 077', errors)
        self.assertEqual(self.state.stat().st_mode & 0o777, 0o755)
        self.state.chmod(0o700)
        self.assertIn('free space', self.invoke(check, '--min-free-mib', '999999999999', success=False))
        self.assertEqual(list(self.state.iterdir()), [])

    def test_linux_controller_fixture(self):
        probe = runpy.run_path(str(ROOT / 'packaging/preflight.py'))['check_systemd']
        with (mock.patch.object(sys, 'platform', 'linux'),
              mock.patch.object(shutil, 'which', return_value='/usr/bin/systemd-run'),
              mock.patch.object(subprocess, 'run') as query,
              mock.patch.object(Path, 'read_text', autospec=True) as read):
            query.return_value.stdout = '/user.slice/fixture.service\n'
            read.return_value = 'memory cpu pids'
            self.assertEqual(list(probe()), [])
            read.assert_called_once_with(Path('/sys/fs/cgroup/user.slice/fixture.service/cgroup.controllers'))
            self.assertEqual(query.call_args.args[0][:3], ['/usr/bin/systemctl', '--user', 'show'])
            read.return_value = 'memory cpu'
            self.assertIn('pids', next(probe()))
            query.side_effect = subprocess.TimeoutExpired('systemctl', 5)
            self.assertIn('user systemd manager', next(probe()))

    def test_fleet_inputs(self):
        self.install()
        registry = self.state / 'registry.json'
        registry.write_text('not JSON')
        (self.state / 'packages').mkdir()
        errors = self.invoke('samsara-preflight', '--role', 'coordinator', '--packages',
                             '--min-free-mib', '1', success=False)
        for name in ('registry.json', 'workers.json', 'packages/catalog.json'):
            self.assertIn(name, errors)
        self.assertNotIn('cargo', errors)
        self.assertEqual(registry.read_text(), 'not JSON')
        self.assertFalse((self.state / 'workers.json').exists())


if __name__ == '__main__':
    unittest.main()
