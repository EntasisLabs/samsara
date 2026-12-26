import os
import shutil
import unittest


class Worker(unittest.TestCase):
    def test_environment(self):
        self.assertEqual(6 * 7, 42)
        self.assertNotIn('SECRET_CANARY', os.environ)
        self.assertIsNone(shutil.which('rustc'))
        self.assertIsNone(shutil.which('cargo'))
        print('Python unittest passed without Rust')
