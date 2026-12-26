const test = require('node:test');
const assert = require('node:assert/strict');

test('Node test passed without Rust', () => {
    assert.equal(6 * 7, 42);
    assert.equal(process.env.SECRET_CANARY, undefined);
    assert.equal(process.env.PATH, '/dev/null');
});
