import hashlib
import json
import os
from pathlib import Path
import subprocess as sp
import tempfile
import unittest
from unittest.mock import patch

import lab


def receipt(job='job-1', attempt=2, settled=1):
    data = lab.baseline().encode()
    log = dict(bytes=len(data), sha256=hashlib.sha256(data).hexdigest(), truncated=False,
               uri=f'file:///state/{job}-{attempt}/step-0.log')
    step = dict(step_id='step-0', exit_code=0, state='success', logs=[log])
    identity = dict(worker_id='alpha', native_job_id=job, native_attempt=attempt)
    run = dict(job_id='native', state='success', steps=[step], attempt=identity)
    spec = dict(id='native', steps=[dict(id='step-0', argv=lab.ARGV)])
    result = dict(version=1, run_id=job, state='success', jobs=[run], workflow=dict(id='bench', jobs=[spec]))
    status = f'Some(Succeeded) started=0 settled_attempts={settled} Succeeded({json.dumps(json.dumps(result))})'
    return dict(result=result, inspect=status)


class Lab(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name) / 'batch'
        for p in (patch.object(lab, 'configured'), patch.object(lab, 'report'),
                  patch.dict(os.environ, CI_STATE=tmp.name), patch.object(lab, 'STOP', lab.threading.Event())):
            p.start()
            self.addCleanup(p.stop)

    def test_real_profile(self):
        self.assertIn('"bench" => "' + ' '.join(lab.ARGV) + '"', Path(__file__).with_name('bench.patch').read_text())
        self.assertEqual(sp.check_output(lab.ARGV, text=True), lab.baseline())
        self.assertEqual(lab.baseline(), '40f72b6821629d807403a6c53e1e5b4608194bafdb662cd3a7caa3dcec31841c\n')

    def test_missing_rustc_never_claims(self):
        with patch.object(lab, 'resources', return_value=dict(cpus=1, ram_mib=999, disk_mib=999)), \
             patch.dict(os.environ, PATH=''), patch.object(lab, 'once') as claim, \
             patch.object(lab.STOP, 'wait', side_effect=lambda _: lab.STOP.set()):
            with self.assertRaisesRegex(ValueError, 'missing rustc'):
                lab.ready()
            lab.worker('alpha', 5)
            claim.assert_not_called()

    def test_health_and_broken_compiler(self):
        for key in ('cpus', 'ram_mib', 'disk_mib', 'rustc'):
            stats = dict(cpus=1, ram_mib=999, disk_mib=999)
            if key != 'rustc':
                stats[key] = 0
            with patch.object(lab, 'resources', return_value=stats), patch('shutil.which', return_value=True), \
                 patch.object(lab, 'call', return_value=''), self.assertRaises(ValueError):
                lab.ready()

    def test_backoff_and_recovery(self):
        def recover(*_):
            lab.STOP.set()
        with patch.object(lab, 'ready', return_value={}), patch.object(lab.STOP, 'wait') as wait, \
             patch.object(lab, 'once', side_effect=[OSError()] * 7 + [None, OSError(), None]) as work:
            wait.side_effect = lambda _: recover() if work.call_count == 10 else None
            lab.worker('alpha', 60)
            self.assertEqual([c.args[0] for c in wait.call_args_list], [1, 2, 4, 8, 16, 30, 30, .3, 1, .3])

    def test_stop_service(self):
        lab.STOP.set()
        with patch('subprocess.Popen') as spawn, patch.object(lab, 'call') as stop, self.assertRaises(TimeoutError):
            spawn.return_value.poll.return_value = None
            lab.once('alpha', 0)
        spawn.return_value.kill.assert_called_once()
        spawn.return_value.wait.assert_called_once()
        stop.assert_called_once_with('systemctl', '--user', 'stop', 'rust-ci-alpha.service', timeout=8)

    def test_winner_after_retry(self):
        for settled in (1, 2):
            self.assertEqual(lab.winner('job-1', receipt(settled=settled)), ('alpha', 2))
        for record in (receipt(settled=0), receipt(settled=3), receipt('job-10'), receipt(attempt=0),
                       dict(receipt(), inspect=receipt(attempt=1)['inspect'])):
            with self.assertRaises(ValueError):
                lab.winner('job-1', record)

    def test_false_success(self):
        for field, value in [('exit_code', 1), ('sha256', 'bad'), ('truncated', True), ('bytes', 0)]:
            record = receipt()
            step = record['result']['jobs'][0]['steps'][0]
            (step if field in step else step['logs'][0])[field] = value
            with self.assertRaisesRegex(ValueError, 'wrong'):
                lab.winner('job-1', record)

    def test_scale_and_duplicate_manifest(self):
        for count in (100, 1000):
            folder = self.folder.with_name(str(count))
            ids = [f'job-{i}' for i in range(count)]
            with patch.object(lab, 'call', side_effect=ids):
                lab.submit(folder, count)
            manifest = lab.manifest_for(folder)
            self.assertEqual(manifest['ids'], ids)
            manifest['ids'][-1] = ids[0]
            lab.save(folder / 'manifest.json', manifest)
            with self.assertRaises(ValueError):
                lab.manifest_for(folder)

    def test_partial_submission_no_retry(self):
        with patch.object(lab, 'call', side_effect=['job-1', 'job-1']) as call, self.assertRaises(ValueError):
            lab.submit(self.folder, 10)
        self.assertEqual(call.call_count, 2)
        with self.assertRaises(ValueError):
            lab.verify(self.folder)

    def test_collect_disconnect_resume_exact_set(self):
        with patch.object(lab, 'call', side_effect=[f'job-{i}' for i in range(10)]):
            lab.submit(self.folder, 10)
        with patch.object(lab, 'call', return_value='Some(DeadLetter) started=0 settled_attempts=1 Failed'), \
             self.assertRaisesRegex(ValueError, 'DeadLetter'):
            lab.collect(self.folder, 1)
        replies = [sp.TimeoutExpired('ci', 1), 'Some(Running) started=0 settled_attempts=0 Pending']
        for i in [*range(1, 10), 0]:
            r = receipt(f'job-{i}')
            replies.extend([r['inspect'], json.dumps(r['result'])])
        with patch.object(lab, 'call', side_effect=replies), patch('time.sleep'):
            lab.collect(self.folder, 5)
            lab.collect(self.folder, 5)
        dest = self.folder / 'results'
        extra = dest / 'duplicate.json'
        extra.write_bytes((dest / 'job-1.json').read_bytes())
        with self.assertRaises(ValueError):
            lab.verify(self.folder)
        extra.unlink()
        (dest / 'job-2.json').unlink()
        with self.assertRaises(ValueError):
            lab.verify(self.folder)


if __name__ == '__main__':
    unittest.main()
