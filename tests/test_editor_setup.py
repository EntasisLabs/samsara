import subprocess
import tempfile
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CI = ROOT / 'capabilities/ci'


class EditorSetup(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.cwd = Path(temp.name)
        self.project = self.cwd / 'my project'

    def setup_editor(self, *args, conflict=False):
        result = subprocess.run([ROOT / 'ci', 'editor-setup', self.project.name, *args],
                                cwd=self.cwd, capture_output=True, text=True)
        if conflict:
            self.assertNotEqual(result.returncode, 0)
            return result.stderr
        self.assertEqual(result.returncode, 0, result.stderr)

    def check_syntax(self, directory):
        config = tomllib.loads((directory / 'grapheme.toml').read_text())
        syntax = Path(config['project']['syntax'])
        self.assertFalse(syntax.is_absolute())
        self.assertEqual((directory / syntax).read_bytes(), (CI / 'syntax.gr').read_bytes())

    def test_fresh_and_template_parity(self):
        self.check_syntax(ROOT)
        self.check_syntax(CI / 'templates/rustci')
        self.setup_editor('--template', 'rustworkspace')
        self.check_syntax(self.project)
        self.assertEqual((self.project / 'ci.gr').read_bytes(),
                         (CI / 'templates/rustworkspace/ci.gr').read_bytes())

    def test_existing_and_rerun(self):
        self.project.mkdir()
        workflow = self.project / 'ci.gr'
        workflow.write_text('pipeline Mine {}')
        self.setup_editor()
        self.check_syntax(self.project)
        config = self.project / 'grapheme.toml'
        config.write_text(config.read_text() + '\n[custom]\nvalue = 1\n')
        before = {p: p.stat().st_mtime_ns for p in self.project.iterdir()}
        self.setup_editor('--template', 'rustci')
        self.assertEqual(before, {p: p.stat().st_mtime_ns for p in self.project.iterdir()})
        self.assertEqual(workflow.read_text(), 'pipeline Mine {}')

    def test_conflicts_create_nothing(self):
        self.project.mkdir()
        for name, data in [('grapheme.toml', '[project]\nsyntax="other.gr"'),
                           ('samsara-syntax.gr', 'custom syntax')]:
            path = self.project / name
            path.write_text(data)
            self.assertIn(name, self.setup_editor('--template', 'rustci', conflict=True))
            self.assertEqual(list(self.project.iterdir()), [path])
            self.assertEqual(path.read_text(), data)
            path.unlink()

    def test_dangling_link(self):
        self.project.mkdir()
        link = self.project / 'ci.gr'
        link.symlink_to(self.cwd / 'outside')
        self.assertIn('regular file', self.setup_editor('--template', 'rustci', conflict=True))
        self.assertFalse(link.exists())
        self.assertEqual(list(self.project.iterdir()), [link])


if __name__ == '__main__':
    unittest.main()
