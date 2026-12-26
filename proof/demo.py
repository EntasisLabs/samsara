"""Exercise already-built binaries. No package managers, shell commands or builds."""
import hashlib
import json
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / 'target/debug'
COORD = BIN / 'universal'
WORKER = BIN / 'samsara-worker'
VENDOR = ROOT / 'vendor/automation'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def invoke(*args, code=0):
    result = subprocess.run([COORD, *args], capture_output=True,
                            env={'PATH': '/dev/null', 'SECRET_CANARY': 'redact'})
    if result.returncode != code:
        raise RuntimeError((args, result))
    return result


def slot(tool, path):
    path = Path(path).resolve()
    return dict(idle=True, arch={'arm64': 'aarch64'}.get(platform.machine(), platform.machine()),
                os={'Darwin': 'macos', 'Linux': 'linux'}[platform.system()],
                tools={tool: dict(path=str(path), sha256=sha(path))})


def demo(tmp):
    src = tmp / 'src'
    workflow = src / '.samsara/ci.gr'
    cat = tmp / 'packages'
    plan = tmp / 'plan.json'
    policy = tmp / 'policy.json'
    shutil.copytree(ROOT / 'proof/source', src)
    shutil.copytree(VENDOR / 'packages', cat)
    text = workflow.read_text()

    def compile_plan():
        data = invoke('plan', src, cat).stdout
        assert invoke('plan', src, cat).stdout == data
        plan.write_bytes(data)
        print('plan', sha(plan), data.decode().strip())
        return json.loads(data)['steps']

    def run(name, grants, code=0):
        policy.write_text(json.dumps(grants))
        return invoke('run', src, plan, policy, tmp / name, code=code)

    for bad in ['"yes"', 'true, discover: false', 'true, typo: false']:
        workflow.write_text(text.replace('discover: true', 'discover: ' + bad))
        print(invoke('plan', src, cat, code=1).stderr.decode().strip())
    imports = ('import { python_test } from "automation/python"\n'
               'import { node_test } from "automation/node"\n')
    workflow.write_text(text.replace('python_test(', 'python::test('))
    invoke('plan', src, cat, code=1)
    workflow.write_text(imports + text)
    error = invoke('plan', src, cat, code=1).stderr
    assert b'expected one CI declaration without imports' in error
    print(error.decode().strip())
    workflow.write_text(imports.replace('automation/node', '../node') + text)
    invoke('plan', src, cat, code=1)
    workflow.write_text(text)
    link = src / 'escape'
    link.symlink_to(cat)
    invoke('plan', src, cat, code=1)
    link.unlink()
    pkg = cat / 'python.json'
    original = pkg.read_bytes()
    pkg.write_bytes(original + b' ')
    assert b'sha256 mismatch' in invoke('plan', src, cat, code=1).stderr
    pkg.write_bytes(original)
    steps = compile_plan()
    assert steps['python'][0]['argv'] == ['python3', '-m', 'unittest', 'discover']
    assert steps['node'][0]['argv'] == ['node', '--test']
    grants = dict(plan_sha256=sha(plan), allow=[], workers={})
    assert b'operation denied' in run('denied', grants, 1).stderr
    grants['allow'] = ['python/python_test', 'node/node_test']
    plan.write_bytes(plan.read_bytes() + b' ')
    assert b'not approved' in run('modified', grants, 1).stderr
    plan.write_bytes(plan.read_bytes()[:-1])
    workflow.write_text(text + '\n')
    assert b'source mismatch' in run('changed', grants, 1).stderr
    workflow.write_text(text)
    py = slot('python3', sys.executable)
    node = slot('node', shutil.which('node'))
    grants['workers'] = {'occupied': dict(py, idle=False), 'wrong': dict(node, os='other'),
                         'stale': dict(py, tools={'python3': dict(py['tools']['python3'], sha256='0'*64)})}
    waiting = run('waiting', grants, 3)
    assert json.loads(waiting.stdout)['jobs'] == {} and not list((tmp / 'waiting').iterdir())
    print(waiting.stderr.decode().strip(), waiting.stdout.decode().strip())
    grants['workers'] = {'slot1': py, 'slot2': node}
    result = run('actual', grants)
    print(result.stderr.decode(), result.stdout.decode())
    assert b'Python unittest passed without Rust' in result.stdout
    assert b'Node test passed without Rust' in result.stdout
    assert json.loads(result.stdout.splitlines()[-1])['jobs'] == {
        name: {'Finished': [1, 'Succeeded']} for name in ('python', 'node')}
    frozen = {p.name: sha(p) for p in (COORD, WORKER, VENDOR / 'samsara.gr')}
    print('freeze', frozen)
    # Only now expose the new workflow, package and independent host grant.
    extra = ROOT / 'proof/go'
    shutil.copyfile(extra / 'ci.gr', workflow)
    shutil.copyfile(extra / 'proof_test.go', src / 'proof_test.go')
    invoke('plan', src, cat, code=1)
    shutil.copyfile(extra / 'go.json', cat / 'go.json')
    lock = cat / 'catalog.json'
    pins = json.loads(lock.read_bytes())
    pins['packages'].append(dict(id='go', version='1.0.0', sha256=sha(cat / 'go.json')))
    lock.write_text(json.dumps(pins))
    steps = compile_plan()
    assert steps['go'][0]['argv'] == ['go', 'test', '-v', 'proof_test.go']
    grants['plan_sha256'] = sha(plan)
    assert b'operation denied' in run('go-denied', grants, 1).stderr
    grants['allow'] = ['go/go_test']
    waiting = run('go-wait', grants, 3)
    assert json.loads(waiting.stdout)['jobs'] == {}
    print('Go', waiting.stderr.decode().strip(), waiting.stdout.decode().strip())
    if go := shutil.which('go'):
        grants['workers'] = {'slot3': slot('go', go)}
        result = run('go-actual', grants)
        assert b'--- PASS: TestFrozenWorker' in result.stdout
        print(result.stderr.decode(), result.stdout.decode())
    else:
        print('No installed Go; real Go execution SKIPPED')
    after = {p.name: sha(p) for p in (COORD, WORKER, VENDOR / 'samsara.gr')}
    assert frozen == after
    print('after', after)
    print('artifacts', tmp)


if __name__ == '__main__':
    demo(Path(tempfile.mkdtemp(dir=ROOT / 'target', prefix='rfc0-')))
