#!/usr/bin/env python3
"""End-to-end test for Samsara asset production pipelines (traits, artifacts, validation, visual review)."""
import hashlib
import json
import os
import platform
import shutil
import stat
import struct
import subprocess as sp
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / 'target' / 'debug' / 'native'
VALIDATOR = ROOT / 'target' / 'debug' / 'samsara-asset-validate'
PACKAGES = ROOT / 'packages'


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def make_png(width=128, height=128, rgba=(40, 120, 220, 255)):
    def chunk(tag, data):
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack('>I', len(data)) + tag + data + struct.pack('>I', crc)

    raw = bytearray()
    pixel = bytes(rgba)
    for _ in range(height):
        raw.append(0)
        raw.extend(pixel * width)
    ihdr = struct.pack('>IIBBBBB', width, height, 8, 6, 0, 0, 0)
    return (
        b'\x89PNG\r\n\x1a\n'
        + chunk(b'IHDR', ihdr)
        + chunk(b'IDAT', zlib.compress(bytes(raw)))
        + chunk(b'IEND', b'')
    )


def make_glb():
    json_chunk = b'{"asset":{"version":"2.0"}}'
    while len(json_chunk) % 4:
        json_chunk += b' '
    total = 12 + 8 + len(json_chunk)
    header = b'glTF' + struct.pack('<II', 2, total)
    chunk_hdr = struct.pack('<I', len(json_chunk)) + b'JSON'
    return header + chunk_hdr + json_chunk


def make_mock_rndr(path: Path, triangles: int = 12000):
    png_hex = make_png(128, 128).hex()
    glb_hex = make_glb().hex()
    script = f"""#!/usr/bin/env python3
import json, pathlib, sys

cmd = sys.argv[1]
if cmd == 'check':
    src = pathlib.Path(sys.argv[2])
    if not src.exists():
        sys.exit(2)
    print('check ok:', src)
elif cmd == 'build':
    out = pathlib.Path(sys.argv[sys.argv.index('--out') + 1])
    out.mkdir(parents=True, exist_ok=True)
    (out / 'hero.glb').write_bytes(bytes.fromhex('{glb_hex}'))
    manifest = {{
        'asset': 'hero',
        'triangles': {triangles},
        'bounds': {{'min': [-1.0, 0.0, -1.0], 'max': [1.0, 2.0, 1.0]}},
    }}
    (out / 'manifest.json').write_text(json.dumps(manifest, indent=2))
    print('built hero')
elif cmd == 'render':
    out = pathlib.Path(sys.argv[sys.argv.index('--out') + 1])
    out.mkdir(parents=True, exist_ok=True)
    sheet = pathlib.Path(sys.argv[sys.argv.index('--sheet') + 1])
    sheet.parent.mkdir(parents=True, exist_ok=True)
    sheet.write_bytes(bytes.fromhex('{png_hex}'))
    print('rendered sheet:', sheet)
else:
    sys.exit(1)
"""
    path.write_text(script)
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def norm_os():
    s = platform.system()
    return 'macos' if s == 'Darwin' else s.lower()


def norm_arch():
    m = platform.machine()
    return 'aarch64' if m == 'arm64' else m


class AssetPipelineTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not NATIVE.exists() or not VALIDATOR.exists():
            sp.run(
                ['cargo', 'build', '--offline', '--locked', '--bin', 'native', '--bin', 'samsara-asset-validate'],
                cwd=ROOT, check=True,
            )

    def _setup_workspace(self, triangles=12000):
        scratch = tempfile.TemporaryDirectory(prefix='samsara-asset-')
        self.addCleanup(scratch.cleanup)
        root = Path(scratch.name).resolve()
        repo = root / 'repo'
        (repo / 'scenes').mkdir(parents=True)
        (repo / 'scenes' / 'hero.gr').write_text('scene hero {}\n')
        (repo / 'pipeline.gr').write_text(
            """pipeline asset_production {
  job "check" {
    step rndr_check(file: "scenes/hero.gr")
  }
  job "build" {
    needs "check"
    step rndr_build(file: "scenes/hero.gr", out: "dist")
    produces "dist/hero.glb"
    produces "dist/manifest.json"
  }
  job "render" {
    needs "check"
    step rndr_render(file: "scenes/hero.gr", out: "renders", width: 128, height: 128, sheet: "renders/sheet.png")
    produces "renders/sheet.png"
  }
  job "validate" {
    needs "build"
    needs "render"
    consumes "dist/hero.glb"
    consumes "dist/manifest.json"
    consumes "renders/sheet.png"
    step asset_validate(
      manifest: "dist/manifest.json",
      glb: "dist/hero.glb",
      image: "renders/sheet.png",
      max_triangles: 50000,
      max_bytes: 1048576,
      min_width: 64,
      min_height: 64,
      report: "reports/validation.json"
    )
    produces "reports/validation.json"
  }
  job "visual_review" {
    needs "validate"
    consumes "renders/sheet.png"
    consumes "reports/validation.json"
    review visual
  }
  job "publish" {
    needs "visual_review"
    consumes "dist/hero.glb"
    consumes "dist/manifest.json"
    step asset_validate(manifest: "dist/manifest.json", glb: "dist/hero.glb")
  }
}
"""
        )

        def git(*args):
            return sp.check_output(
                ['git', '-c', 'user.name=CI', '-c', 'user.email=test@example.org',
                 '-c', 'core.hooksPath=/dev/null', *args],
                cwd=repo, text=True,
            ).strip()

        git('init', '-q')
        git('add', '.')
        git('commit', '-qm', 'asset pipeline fixture')
        oid = git('rev-parse', 'HEAD')

        mock_rndr = root / 'rndr-script'
        make_mock_rndr(mock_rndr, triangles=triangles)

        packages = root / 'packages'
        packages.mkdir()
        shutil.copy2(PACKAGES / 'rndr.json', packages / 'rndr.json')
        shutil.copy2(PACKAGES / 'asset_validate.json', packages / 'asset_validate.json')
        (packages / 'catalog.json').write_text(json.dumps({
            'sdk': 1,
            'packages': [
                {'id': 'rndr', 'version': '1.0.0', 'sha256': sha(packages / 'rndr.json')},
                {'id': 'asset_validate', 'version': '1.0.0', 'sha256': sha(packages / 'asset_validate.json')},
            ],
        }))

        tools = {
            'rndr_script': {'path': str(mock_rndr), 'sha256': sha(mock_rndr)},
            'samsara_asset_validate': {'path': str(VALIDATOR), 'sha256': sha(VALIDATOR)},
        }
        slot = {'os': norm_os(), 'arch': norm_arch(), 'idle': True, 'tools': tools}
        (root / 'workers.json').write_text(json.dumps({
            'cpu-1': {**slot, 'traits': ['cpu']},
            'gpu-1': {**slot, 'traits': ['cpu', 'gpu']},
        }))
        (root / 'registry.json').write_text(json.dumps([{
            'id': 'demo-assets',
            'root': str(repo),
            'commit': oid,
            'workflow': 'pipeline.gr',
            'checks': [
                'rndr/rndr_check',
                'rndr/rndr_build',
                'rndr/rndr_render',
                'asset_validate/asset_validate',
            ],
        }]))

        env = dict(os.environ)
        env.pop('SAMSARA_SURREAL_CONFIG', None)
        return root, oid, env

    def _cli(self, root, env, *args, check=True, binary=False):
        res = sp.run(
            [str(NATIVE), *args],
            cwd=root, env=env, capture_output=True, text=not binary, timeout=30,
        )
        if check:
            self.assertEqual(res.returncode, 0, f'cmd={args}\nstderr={res.stderr}\nstdout={res.stdout}')
        return res

    def test_asset_pipeline_approve_and_review_dashboard(self):
        root, oid, env = self._setup_workspace(triangles=12000)
        run_id = self._cli(root, env, 'graph-submit', 'demo-assets', oid, '2').stdout.strip()
        self._cli(root, env, 'graph-local', 'coordinator', 'cpu-1', 'gpu-1')
        status = json.loads(self._cli(root, env, 'graph-status', run_id).stdout)

        # Paused at visual_review; publish must not have run yet.
        jobs = status['progress']['snapshot']['jobs']
        self.assertEqual(jobs['check'], {'Finished': [1, 'Succeeded']})
        self.assertEqual(jobs['build'], {'Finished': [1, 'Succeeded']})
        self.assertEqual(jobs['render'], {'Finished': [1, 'Succeeded']})
        self.assertEqual(jobs['validate'], {'Finished': [1, 'Succeeded']})
        self.assertEqual(jobs['visual_review'], {'AwaitingReview': 1})
        self.assertNotIn('publish', jobs)

        # Verify render ran on the gpu-1 worker via trait routing.
        history = {r['attempt']['id']: r for r in status['progress']['history']}
        self.assertEqual(history['render']['worker'], 'gpu-1')
        self.assertEqual(history['visual_review']['review']['status'], 'pending')

        # Verify binary PNG artifact can be fetched via graph-artifact.
        png_bytes = self._cli(
            root, env, 'graph-artifact', run_id, 'render', '1', 'renders/sheet.png', binary=True
        ).stdout
        self.assertTrue(png_bytes.startswith(b'\x89PNG\r\n\x1a\n'))

        # Verify dashboard/medousa.py and dashboard/review.py render cleanly without scripts.
        status_file = root / 'status.json'
        status_file.write_text(json.dumps(status))
        medousa = sp.run(
            [sys.executable, '-B', str(ROOT / 'dashboard' / 'medousa.py'), '--format', 'html', str(status_file)],
            capture_output=True, text=True, check=True,
        ).stdout
        self.assertIn('AwaitingReview', medousa)
        self.assertNotIn('<script', medousa)

        review_html = sp.run(
            [sys.executable, '-B', str(ROOT / 'dashboard' / 'review.py'), str(status_file),
             '--workdir', str(root), '--native-bin', str(NATIVE)],
            cwd=root, env=env, capture_output=True, text=True, check=True,
        ).stdout
        self.assertIn('data:image/png;base64,', review_html)
        self.assertEqual(review_html.count('<figure class="card">'), 1)
        self.assertEqual(review_html.count('Validation report:'), 1)
        self.assertIn('reports/validation.json', review_html)
        self.assertIn('graph-review', review_html)
        self.assertNotIn('<script', review_html)

        # Approve visual review and resume the graph runner.
        self._cli(
            root, env, 'graph-review', run_id, 'visual_review', 'approve',
            '--reviewer', 'artist1', '--note', 'silhouette looks clean',
        )
        self._cli(root, env, 'graph-local', 'coordinator', 'cpu-1', 'gpu-1')
        final = json.loads(self._cli(root, env, 'graph-status', run_id).stdout)
        self.assertEqual(final['state'], 'Succeeded')
        self.assertEqual(final['progress']['snapshot']['jobs']['visual_review'], {'Finished': [1, 'Succeeded']})
        self.assertEqual(final['progress']['snapshot']['jobs']['publish'], {'Finished': [1, 'Succeeded']})

    def test_asset_pipeline_reject_skips_publish(self):
        root, oid, env = self._setup_workspace(triangles=12000)
        run_id = self._cli(root, env, 'graph-submit', 'demo-assets', oid, '2').stdout.strip()
        self._cli(root, env, 'graph-local', 'coordinator', 'cpu-1', 'gpu-1')
        self._cli(
            root, env, 'graph-review', run_id, 'visual_review', 'reject',
            '--reviewer', 'artist1', '--note', 'bad lighting',
        )
        self._cli(root, env, 'graph-local', 'coordinator', 'cpu-1', 'gpu-1')
        final = json.loads(self._cli(root, env, 'graph-status', run_id).stdout)
        self.assertEqual(final['state'], 'DeadLetter')
        self.assertEqual(final['progress']['snapshot']['jobs']['visual_review'], {'Finished': [1, 'Failed']})
        self.assertIn('publish', final['progress']['skipped'])

    def test_asset_validation_fails_on_triangle_budget(self):
        root, oid, env = self._setup_workspace(triangles=99999)
        run_id = self._cli(root, env, 'graph-submit', 'demo-assets', oid, '2').stdout.strip()
        self._cli(root, env, 'graph-local', 'coordinator', 'cpu-1', 'gpu-1')
        status = json.loads(self._cli(root, env, 'graph-status', run_id).stdout)
        self.assertEqual(status['state'], 'DeadLetter')
        self.assertEqual(status['progress']['snapshot']['jobs']['validate'], {'Finished': [1, 'Failed']})
        self.assertIn('visual_review', status['progress']['skipped'])
        self.assertIn('publish', status['progress']['skipped'])


if __name__ == '__main__':
    unittest.main()
