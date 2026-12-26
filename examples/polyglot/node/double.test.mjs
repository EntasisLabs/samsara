import { test } from 'node:test';
import assert from 'node:assert/strict';
import { double } from './double.mjs';

test('doubles negative', () => assert.equal(double(-21), -42));
