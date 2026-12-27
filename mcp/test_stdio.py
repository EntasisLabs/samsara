"""Exercise the bridge as a separate process against an executable CLI fixture."""
import json
import sqlite3
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SERVER = Path(__file__).resolve().with_name('samsara_mcp.py')
OID = 'a' * 40
SUBMIT = dict(repo='demo', oid=OID, limit=1)
CASES = ['failure', 'bad', 'double', 'wrong', 'unknown', 'exit', 'false', 'version', 'big', 'slow']
STATES = ['Enqueued', 'Leased', 'Running', 'Succeeded', 'Failed', 'DeadLetter', 'Canceled']
INVALID = ['Queued', 'Pending', 'Scheduled', 'Retrying', 'RetryWait', 'Cancelled', 'enqueued', 'Unknown']
KEYS = CASES + ['state-' + s for s in STATES + INVALID] + ['history', 'bad-check', 'bad-code', 'swap']


def run_id(key):
    return 'job-' + str(KEYS.index(key) + 100)


STUB = 'keys = ' + repr(KEYS) + '\n' + r'''
import json, os, sys, time
assert os.getcwd() == os.environ['CI_STATE']
assert os.environ['PATH'] == '/usr/bin:/bin'
assert not {'TOKEN', 'HOME', 'PYTHONPATH', 'SAMSARA_HOME'}.intersection(os.environ)
assert sys.stdin.read() == ''
assert sys.argv[1] == '--json'
with open('calls', 'a') as f:
    print(json.dumps(sys.argv[1:]), file=f)
print('SECRET', file=sys.stderr)
op, run = sys.argv[2:4]
key = keys[int(run[4:])-100] if run.startswith('job-') and int(run[4:]) >= 100 else run
if key == 'swap':
    os.rename('jobs.db', 'old')
    import shutil
    shutil.copy('old', 'jobs.db')
if key == 'slow': time.sleep(45)
if key == 'big': print('SECRET' * 200000)
if key == 'bad': print('not-json SECRET')
if key == 'double': print('{}')
if key == 'failure':
    print(json.dumps(dict(version=1, ok=False, error=dict(code='SECRET', message='SECRET'))))
    sys.exit(1)
if op == 'status':
    data = dict(id=run, state='Failed', submission=dict(repo='demo', commit='a'*40), log='SECRET')
    if key in ('history', 'bad-check', 'bad-code'):
        step = dict(check='/SECRET' if key == 'bad-check' else 'test', log='SECRET',
                    exit=True if key == 'bad-code' else 101, result_ref='SECRET')
        data['progress'] = dict(history=[dict(attempt=dict(id='build', number=n), state='Failed',
                                             steps=[step], worker='SECRET') for n in range(1, 11)])
    if key == 'wrong': data['id'] = 'job-2'
    if key.startswith('state-'): data['state'] = key[6:]
    if key == 'unknown': data['state'] = 'SECRET'
else:
    data = dict(run_id='job-1', debug='SECRET')
print(json.dumps(dict(version=2 if key == 'version' else 1, ok=key != 'false', data=data)))
if key == 'exit': sys.exit(2)
'''


def request(method, params=None):
    return json.dumps(dict(jsonrpc='2.0', method=method, id=7, params=params or {}))


def call(name, **values):
    return request('tools/call', dict(name='samsara_' + name, arguments=values))


INIT = request('initialize', dict(protocolVersion='2025-06-18', capabilities={},
                                  clientInfo=dict(name='test', version='1')))
READY = json.dumps(dict(jsonrpc='2.0', method='notifications/initialized'))
LIST = request('tools/list')


class Bridge(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.state = self.root / 'private state'
        self.state.mkdir(mode=0o700)
        self.cli = self.root / 'samsara ; false'
        self.cli.write_text('#!' + sys.executable + ' -I\n' + STUB)
        self.cli.chmod(0o700)
        self.env = dict(CI_STATE=str(self.state), TOKEN='SECRET', PATH='/untrusted', HOME='/untrusted',
                        PYTHONPATH='/untrusted', SAMSARA_HOME='/untrusted')
        self.cmd = [sys.executable, '-I', str(SERVER), '--cli', str(self.cli)]

    def exchange(self, *lines, flags=(), invalid=False, end="\n"):
        process = subprocess.run(self.cmd + list(flags), env=self.env, cwd=self.root,
                                 input='\n'.join(lines) + end, capture_output=True,
                                 text=True, timeout=20)
        self.assertNotIn('SECRET', process.stdout + process.stderr)
        if invalid:
            self.assertNotEqual(process.returncode, 0)
            self.assertEqual(process.stdout, '')
            return
        self.assertEqual(process.returncode, 0, process.stderr)
        self.assertEqual(process.stderr, '')
        replies = [json.loads(line) for line in process.stdout.splitlines()]
        for reply in replies:
            self.assertEqual(reply['jsonrpc'], '2.0')
        return replies

    def calls(self):
        return [json.loads(line) for line in (self.state / 'calls').read_text().splitlines()]

    def test_default(self):
        replies = self.exchange(LIST, INIT, LIST, READY, request('ping'), LIST,
                                call('submit', **SUBMIT), call('cancel', run_id='job-1'),
                                call('status', run_id='job-1'))
        self.assertEqual(len(replies), 8)
        self.assertTrue(all(r['id'] == 7 for r in replies))
        for i in (0, 2, 5, 6):
            self.assertIn('error', replies[i])
        self.assertEqual(replies[1]['result']['protocolVersion'], '2025-06-18')
        self.assertEqual(replies[3]['result'], {})
        self.assertEqual([t['name'] for t in replies[4]['result']['tools']], ['samsara_status'])
        result = replies[-1]['result']
        self.assertFalse(result['isError'])
        self.assertEqual(json.loads(result['content'][0]['text']),
                         dict(run_id='job-1', state='Failed', repo='demo', oid=OID))
        self.assertEqual(self.calls(), [['--json', 'status', 'job-1']])

    def test_engine_states(self):
        replies = self.exchange(INIT, READY, *[call('status', run_id=run_id('state-' + s)) for s in STATES])
        self.assertEqual(len(replies), len(STATES) + 1)
        for state, reply in zip(STATES, replies[1:]):
            with self.subTest(state=state):
                result = reply['result']
                self.assertFalse(result['isError'])
                self.assertEqual(json.loads(result['content'][0]['text'])['state'], state)

    def test_reject_non_engine_states(self):
        replies = self.exchange(INIT, READY, *[call('status', run_id=run_id('state-' + s)) for s in INVALID])
        self.assertEqual(len(replies), len(INVALID) + 1)
        for state, reply in zip(INVALID, replies[1:]):
            with self.subTest(state=state):
                self.assertTrue(reply['result']['isError'])

    def test_scoped(self):
        denied = [call('submit', **dict(SUBMIT, **change)) for change in
                  [dict(repo='other'), dict(oid='b'*40), dict(limit=True), dict(limit=2),
                   dict(limit=1.0), dict(state='other')]] + [call('cancel', run_id='job-2')]
        submit = call('submit', **SUBMIT)
        cancel = call('cancel', run_id='job-1')
        replies = self.exchange(INIT, READY, LIST, *denied, submit, cancel, submit, cancel,
                                flags=['--allow-submit', 'demo', OID, '1', '--allow-cancel', 'job-1'])
        tools = replies[1]['result']['tools']
        self.assertEqual([t['annotations']['readOnlyHint'] for t in tools], [True, False, False])
        self.assertEqual([t['annotations']['destructiveHint'] for t in tools], [False, False, True])
        for reply in replies[2:-4] + replies[-2:]:
            self.assertEqual(reply['error']['code'], -32602)
        for reply in replies[-4:-2]:
            self.assertEqual(json.loads(reply['result']['content'][0]['text']), dict(run_id='job-1'))
        self.assertEqual(self.calls(), [['--json', 'submit', 'demo', OID, '1'],
                                        ['--json', 'cancel', 'job-1']])

    def test_bad_requests(self):
        replies = self.exchange(INIT, READY, '{', '{"id":1,"id":2}', '[]', request('other'),
                                *[call('status', run_id=x) for x in
                                  [True, [], {}, None, '../x', '-v', 'x\ny', 'x'*129]],
                                call('status', run_id='job-1', cli='other'), 'x'*65537, LIST)
        self.assertEqual(len(replies), 15)
        self.assertTrue(all('error' in r for r in replies[1:]))
        self.assertFalse((self.state / 'calls').exists())

    def test_cli_errors_and_recovery(self):
        replies = self.exchange(INIT, READY, *[call('status', run_id=run_id(k)) for k in CASES], request('ping'))
        self.assertEqual(len(replies), len(CASES) + 2)
        for reply in replies[1:-1]:
            self.assertTrue(reply['result']['isError'])
        self.assertEqual(replies[-1]['result'], {})

    def test_incomplete_frame(self):
        replies = self.exchange(INIT, READY, call('cancel', run_id='job-1'),
                                flags=['--allow-cancel', 'job-1'], end='')
        self.assertIn('error', replies[-1])
        self.assertFalse((self.state / 'calls').exists())

    def test_lost_mutation(self):
        cancel = call('cancel', run_id=run_id('failure'))
        replies = self.exchange(INIT, READY, cancel, cancel, flags=['--allow-cancel', run_id('failure')])
        self.assertTrue(replies[1]['result']['isError'])
        self.assertIn('error', replies[2])
        self.assertEqual(len(self.calls()), 1)

    def test_diagnostics(self):
        replies = self.exchange(INIT, READY, *[call('status', run_id=run_id(k), include_failures=True)
                                               for k in ('history', 'bad-check', 'bad-code')],
                                call('status', run_id='job-1', include_failures=1))
        data = json.loads(replies[1]['result']['content'][0]['text'])
        self.assertIs(data['truncated'], True)
        self.assertEqual(data['failures'], [dict(job='build', attempt=n, reason='Failed',
                                                 last_check='test', exit=101) for n in range(10, 2, -1)])
        for reply in replies[2:4]:
            self.assertTrue(reply['result']['isError'])
        self.assertIn('error', replies[4])

    def test_state_pin(self):
        flags = ['--state', str(self.state), '--allow-cancel', 'job-1']
        cancel = call('cancel', run_id='job-1')
        db = self.state / 'jobs.db'
        self.exchange(INIT, flags=flags, invalid=True)
        db.write_text('SECRET')
        self.exchange(INIT, flags=flags, invalid=True)
        db.unlink()
        with sqlite3.connect(db) as con:
            con.execute('create table demo(x)')
        con.close()
        db.rename(self.state / 'SECRET')
        db.symlink_to('SECRET')
        self.exchange(INIT, flags=flags, invalid=True)
        db.unlink()
        (self.state / 'SECRET').rename(db)
        db.chmod(0o666)
        self.exchange(INIT, flags=flags, invalid=True)
        db.chmod(0o600)
        self.env['SAMSARA_SURREAL_CONFIG'] = '/SECRET'
        self.exchange(INIT, flags=flags, invalid=True)
        del self.env['SAMSARA_SURREAL_CONFIG']
        self.env['CI_STATE'] = str(self.root)
        self.exchange(INIT, READY, cancel, flags=flags, invalid=True)
        del self.env['CI_STATE']
        self.exchange(INIT, flags=flags + flags[:2], invalid=True)
        replies = self.exchange(INIT, READY, call('status', run_id=run_id('swap')), cancel, cancel,
                                flags=flags)
        self.assertFalse(replies[1]['result']['isError'])
        self.assertTrue(replies[2]['result']['isError'])
        self.assertIn('error', replies[3])
        self.assertEqual(self.calls(), [['--json', 'status', run_id('swap')]])

    def test_operator_configuration(self):
        for flags in [['--allow-submit', 'demo', 'main', '1'], ['--allow-submit', 'demo', OID, '5'],
                      ['--allow-cancel', '../x'], ['--unknown', 'SECRET']]:
            self.exchange(INIT, flags=flags, invalid=True)
        self.env['SAMSARA_SURREAL_CONFIG'] = '/SECRET'
        self.exchange(INIT, invalid=True)
        del self.env['SAMSARA_SURREAL_CONFIG']
        self.cli.chmod(0o777)
        self.exchange(INIT, invalid=True)
        self.cli.chmod(0o700)
        self.state.chmod(0o755)
        self.exchange(INIT, invalid=True)
        self.state.chmod(0o700)
        self.cmd[-1] = self.cli.name
        self.exchange(INIT, invalid=True)
        self.cmd[-1] = str(self.cli)
        self.env['CI_STATE'] = self.state.name
        self.exchange(INIT, invalid=True)
        del self.env['CI_STATE']
        self.exchange(INIT, invalid=True)


if __name__ == '__main__':
    unittest.main()
