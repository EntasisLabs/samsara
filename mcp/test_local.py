"""Real stdio client and disposable local fleet. Build samsara and native first."""
import json
import os
import shutil
from pathlib import Path
import runpy
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
FLEET = runpy.run_path(str(ROOT / 'tests/test_package_fleet.py'))
SERVER = ROOT / 'mcp/samsara_mcp.py'
CLI = ROOT / 'target/debug/samsara'


def request(method, **params):
    return dict(jsonrpc='2.0', method=method, params=params)


def call(name, **arguments):
    return request('tools/call', name='samsara_' + name, arguments=arguments)


class Local(unittest.TestCase):
    def client(self, *messages, flags=(), conflict=None):
        frames = [request('initialize', protocolVersion='2025-11-25', capabilities={},
                          clientInfo=dict(name='local', version='1')),
                  request('notifications/initialized'), request('tools/list'), *messages]
        for i, frame in enumerate(frames):
            if i != 1:
                frames[i] = dict(frame, id=i)
        proc = subprocess.run([sys.executable, '-I', SERVER, '--cli', CLI, '--state', self.state, *flags],
                              input=''.join(json.dumps(f) + '\n' for f in frames), text=True,
                              env={} if conflict is None else {'CI_STATE': str(conflict)},
                              capture_output=True, timeout=30)
        if conflict is not None:
            self.assertNotEqual(proc.returncode, 0)
            self.assertEqual(proc.stdout, '')
            return
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertNotIn(str(self.state), proc.stdout)
        replies = [json.loads(line) for line in proc.stdout.splitlines()]
        self.assertEqual([r['id'] for r in replies], [0, *range(2, len(frames))])
        self.assertEqual(replies[0]['result']['protocolVersion'], '2025-11-25')
        self.assertEqual(replies[1]['result']['tools'][0]['name'], 'samsara_status')
        return replies[2:]

    def data(self, reply):
        result = reply['result']
        self.assertFalse(result['isError'])
        return json.loads(result['content'][0]['text'])

    @unittest.skipUnless(shutil.which('grapheme'), 'requires Grapheme CLI')
    def test_medousa_query(self):
        # Check the literal host call, not gateway authorization or execution.
        ast = json.loads(subprocess.check_output(['grapheme', 'parse', ROOT / 'mcp/status.gr', '--json'],
                                                 timeout=10))
        query, = ast['definitions']
        pipeline, = query['Query']['pipelines']
        step, = pipeline['steps']
        field = step['Field']
        self.assertEqual((field['module'], field['name']), ('medousa', 'invoke'))
        args = dict(field['args'])
        self.assertEqual(args['tool'], {'String': 'cognition_capability'})
        params = dict(args['input']['Object'])
        self.assertEqual(params['action'], {'String': 'mcp.invoke'})
        self.assertEqual(params['server_id'], {'String': 'samsara'})
        self.assertEqual(params['tool_name'], {'String': 'samsara_status'})
        self.assertEqual(dict(params['input']['Object']),
                         {'run_id': {'String': 'job-1'}, 'include_failures': {'Bool': True}})

    def test_fleet(self):
        def fixture():
            f = FLEET['Fleet']()
            self.addCleanup(f.doCleanups)
            f.setUp()
            f.submit('job "bad" { max_attempts 2 step reject() }')
            return f

        fleet, other = fixture(), fixture()
        self.state = fleet.root
        self.assertEqual(other.run_id, fleet.run_id)
        cancel = call('cancel', run_id=fleet.run_id)
        self.client(cancel, flags=['--allow-cancel', fleet.run_id], conflict=other.root)
        for f in (fleet, other):
            self.assertEqual(f.status()['state'], 'Enqueued')
        fleet.cli(*FLEET['LOCAL'])
        status, missing, denied = self.client(call('status', run_id=fleet.run_id, include_failures=True),
                                              call('status', run_id='job-9999'), cancel)
        data = self.data(status)
        self.assertIn(data['state'], ('Failed', 'DeadLetter'))
        self.assertEqual(data['failures'], [dict(job='bad', attempt=n, reason='Failed',
                                                 last_check='reject', exit=1) for n in (2, 1)])
        if os.environ.get('RMCP_PROBE'):
            output = subprocess.check_output([os.environ['RMCP_PROBE'], sys.executable, '-I', SERVER,
                                              '--cli', CLI, '--state', self.state], env={}, timeout=20)
            self.assertEqual(self.data(dict(result=json.loads(output))), data)
        self.assertTrue(missing['result']['isError'])
        self.assertEqual(denied['error']['code'], -32602)
        oid = data['oid']
        submit = call('submit', repo='repo', oid=oid, limit=2)
        created, replay = self.client(submit, submit, flags=['--allow-submit', 'repo', oid, '2'])
        run = self.data(created)['run_id']
        self.assertEqual(replay['error']['code'], -32602)
        status = call('status', run_id=run)
        before, canceled, after = self.client(status, call('cancel', run_id=run), status,
                                              flags=['--allow-cancel', run])
        self.assertEqual(self.data(before)['state'], 'Enqueued')
        self.assertEqual(self.data(canceled), dict(run_id=run))
        self.assertEqual(self.data(after)['state'], 'Canceled')
        self.assertEqual(other.status()['state'], 'Enqueued')


if __name__ == '__main__':
    unittest.main()
