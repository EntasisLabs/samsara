import unittest

from . import double


class DoubleTest(unittest.TestCase):
    def test_negative(self):
        self.assertEqual(double(-21), -42)
