"""Local, capability-limited MCP bridge to the Samsara JSON CLI (POSIX)."""
import argparse
import json
import os
import re
import selectors
import signal
import stat
import subprocess
import sys
import time


FRAME = 65536
OUTPUT = 2 ** 20
TIMEOUT = 10
VERSIONS = ('2025-11-25', '2025-06-18', '2025-03-26', '2024-11-05')
IDENT = r'[A-Za-z0-9][A-Za-z0-9_.-]{0,127}'
RUN = r'job-[0-9]{1,124}'
OID = r'[0-9a-f]{40}(?:[0-9a-f]{24})?'
# Graph status serializes stasis-rs 0.19.0 JobState, not the DAG outcome.
STATES = {'Enqueued', 'Leased', 'Running', 'Succeeded', 'Failed', 'DeadLetter', 'Canceled'}


def require(condition):
    if not condition:
        raise ValueError


def matches(pattern, value):
    return isinstance(value, str) and re.fullmatch(pattern, value) is not None


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def reject(_):
    raise ValueError


def decode(raw):
    return json.loads(raw.decode('utf-8'), object_pairs_hook=unique, parse_constant=reject)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise ValueError


def configure():
    parser = Parser(allow_abbrev=False)
    parser.add_argument('--state', action='append', metavar='DIR')
    parser.add_argument('--cli', required=True)
    parser.add_argument('--allow-submit', nargs=3, metavar=('REPO', 'OID', 'LIMIT'))
    parser.add_argument('--allow-cancel', metavar='RUN')
    args = parser.parse_args()
    args.database = None
    if args.state is None:
        args.state = os.environ.get('CI_STATE', '')
    else:
        require(len(args.state) == 1)
        args.state = args.state[0]
        require(os.environ.get('CI_STATE', args.state) == args.state)
        args.database = os.path.join(args.state, 'jobs.db')
    # Never silently redirect remote-store operators to a different, local run.
    require('SAMSARA_SURREAL_CONFIG' not in os.environ)
    args.pin = check_paths(args)
    if args.allow_submit is not None:
        repo, oid, limit = args.allow_submit
        require(matches(IDENT, repo) and matches(OID, oid))
        require(matches('[1-4]', limit))
        args.allow_submit = dict(repo=repo, oid=oid, limit=int(limit))
    if args.allow_cancel is not None:
        require(matches(RUN, args.allow_cancel))
        args.allow_cancel = dict(run_id=args.allow_cancel)
    return args


def check_paths(args):
    for path in (args.cli, args.state):
        require(os.path.isabs(path) and os.path.realpath(path) == path)
    cli = os.stat(args.cli)
    require(stat.S_ISREG(cli.st_mode) and os.access(args.cli, os.X_OK))
    require(cli.st_uid in (0, os.geteuid()) and not cli.st_mode & 0o022)
    state = os.stat(args.state)
    require(stat.S_ISDIR(state.st_mode) and state.st_uid == os.geteuid())
    require(stat.S_IMODE(state.st_mode) == 0o700)
    if args.database:
        db = os.lstat(args.database)
        require(stat.S_ISREG(db.st_mode) and db.st_uid == os.geteuid() and db.st_nlink == 1)
        require(not db.st_mode & 0o022)
        with open(args.database, 'rb') as source:
            require(source.read(16) == b'SQLite format 3\0')
        return state.st_dev, state.st_ino, db.st_dev, db.st_ino


def diagnostics(history):
    require(isinstance(history, list))
    failures = []
    for row in reversed(history):
        reason = row['state']
        if reason in ('Running', 'Succeeded', 'Cancelled'):
            continue
        require(reason in ('Failed', 'TimedOut', 'LogLimit', 'Interrupted', 'Disconnected'))
        if len(failures) == 8:
            return dict(failures=failures, truncated=True)
        job, number = row['attempt']['id'], row['attempt']['number']
        require(matches(IDENT, job) and type(number) is int and 1 <= number < 2**32)
        steps = row['steps']
        require(isinstance(steps, list))
        failure = dict(job=job, attempt=number, reason=reason)
        if steps:
            check, code = steps[-1]['check'], steps[-1]['exit']
            require(matches(IDENT, check))
            require(code is None or (type(code) is int and -(2**31) <= code < 2**31))
            failure.update(last_check=check, exit=code)
        failures.append(failure)
    return dict(failures=failures, truncated=False)


def invoke(args, argv, include_failures):
    require(check_paths(args) == args.pin)
    deadline = time.monotonic() + TIMEOUT
    proc = subprocess.Popen([args.cli, '--json', *argv], cwd=args.state,
                            env={'CI_STATE': args.state, 'PATH': '/usr/bin:/bin'},
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, start_new_session=True)
    raw = bytearray()
    try:
        with proc.stdout, selectors.DefaultSelector() as poll:
            poll.register(proc.stdout, selectors.EVENT_READ)
            while True:
                remaining = deadline - time.monotonic()
                require(remaining > 0 and poll.select(remaining))
                chunk = os.read(proc.stdout.fileno(), 16384)
                if not chunk:
                    break
                require(len(raw) + len(chunk) <= OUTPUT)
                raw.extend(chunk)
            require(proc.wait(timeout=deadline - time.monotonic()) == 0)
    finally:
        if proc.returncode is None:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            proc.wait(timeout=1)
    reply = decode(raw)
    require(isinstance(reply, dict) and set(reply) == {'version', 'ok', 'data'})
    require(type(reply['version']) is int and reply['version'] == 1 and reply['ok'] is True)
    data = reply['data']
    require(isinstance(data, dict))
    if argv[0] == 'status':
        # Never forward arbitrary graph fields (plans, logs, diagnostics, etc.).
        require(data['id'] == argv[1] and data['state'] in STATES)
        sub = data['submission']
        require(matches(IDENT, sub['repo']) and matches(OID, sub['commit']))
        result = dict(run_id=data['id'], state=data['state'], repo=sub['repo'], oid=sub['commit'])
        if include_failures:
            result.update(diagnostics(data['progress']['history']))
        return result
    run = data['run_id']
    require(matches(RUN, run) and (argv[0] != 'cancel' or run == argv[1]))
    return dict(run_id=run)


def tool(name, description, fields, optional=None):
    schema = dict(type='object', properties={**fields, **(optional or {})},
                  required=list(fields), additionalProperties=False)
    return dict(name='samsara_' + name, description=description, inputSchema=schema,
                annotations=dict(readOnlyHint=name == 'status', destructiveHint=name == 'cancel'))


def tools(args):
    yield tool('status', 'Read one graph snapshot. Only Succeeded is green.',
               {'run_id': dict(type='string', pattern='^' + RUN + '$')},
               {'include_failures': dict(type='boolean', description='Include up to eight failed attempts.')})
    for name, approval in [('submit', args.allow_submit), ('cancel', args.allow_cancel)]:
        if approval:
            fields = {key: dict(type='integer' if key == 'limit' else 'string', enum=[value])
                      for key, value in approval.items()}
            yield tool(name, name.capitalize() + ' approved work once. Never retry automatically.', fields)


def authorize(args, params, used):
    require(set(params) == {'name', 'arguments'})
    name, values = params['name'], params['arguments']
    require(isinstance(values, dict))
    if name == 'samsara_status':
        require(not values.keys() - {'run_id', 'include_failures'} and matches(RUN, values.get('run_id')))
        require(type(values.get('include_failures', False)) is bool)
        return ['status', values['run_id']]
    if name == 'samsara_submit':
        require(type(values.get('limit')) is int and values == args.allow_submit)
        argv = ['submit', values['repo'], values['oid'], str(values['limit'])]
    else:
        require(name == 'samsara_cancel' and values == args.allow_cancel)
        argv = ['cancel', values['run_id']]
    require(name not in used)
    used.add(name)  # Even a lost reply may mean the mutation committed.
    return argv


def error(rid, code, message):
    return dict(jsonrpc='2.0', id=rid, error=dict(code=code, message=message))


class Session:
    def __init__(self, args):
        self.args = args
        self.phase = 'new'
        self.used = set()

    def handle(self, msg):
        if not isinstance(msg, dict) or msg.get('jsonrpc') != '2.0' or not isinstance(msg.get('method'), str):
            return error(None, -32600, 'Invalid request')
        method = msg['method']
        params = msg.get('params', {})
        if 'id' not in msg:
            if (method == 'notifications/initialized' and self.phase == 'starting'
                    and isinstance(params, dict) and not params.keys() - {'_meta'}):
                self.phase = 'ready'
            return None
        rid = msg['id']
        if not ((type(rid) is int and abs(rid) < 2 ** 53) or (isinstance(rid, str) and len(rid) <= 128)):
            return error(None, -32600, 'Invalid request')
        invalid = error(rid, -32602, 'Invalid or unauthorized parameters')
        if not isinstance(params, dict) or msg.keys() - {'jsonrpc', 'id', 'method', 'params'}:
            return invalid
        if not isinstance(params.pop('_meta', {}), dict):
            return invalid
        if method == 'initialize' and self.phase == 'new':
            version = params.get('protocolVersion')
            if (not isinstance(version, str) or not isinstance(params.get('capabilities'), dict)
                    or not isinstance(params.get('clientInfo'), dict)):
                return invalid
            result = dict(protocolVersion=version if version in VERSIONS else VERSIONS[0],
                          capabilities={'tools': {}}, serverInfo=dict(name='samsara', version='1.0.0'))
            self.phase = 'starting'
        elif method == 'ping' and not params:
            result = {}
        elif self.phase != 'ready' or method == 'initialize':
            return error(rid, -32600, 'Invalid lifecycle state')
        elif method == 'tools/list':
            if params:
                return invalid
            result = dict(tools=list(tools(self.args)))
        elif method == 'tools/call':
            try:
                argv = authorize(self.args, params, self.used)
            except ValueError:
                return invalid
            try:
                text = json.dumps(invoke(self.args, argv, params['arguments'].get('include_failures', False)))
                failed = False
            except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError, RecursionError):
                text = 'CLI failed or returned invalid data. Reconcile mutations before retrying.'
                failed = True
            result = dict(content=[dict(type='text', text=text)], isError=failed)
        else:
            return error(rid, -32601, 'Method not found')
        return dict(jsonrpc='2.0', id=rid, result=result)


def main():
    os.umask(0o077)
    session = Session(configure())
    while True:
        line = sys.stdin.buffer.readline(FRAME + 1)
        if not line:
            return
        if len(line) > FRAME:
            print(json.dumps(error(None, -32600, 'Frame too large')), flush=True)
            return
        if not line.endswith(b'\n'):
            print(json.dumps(error(None, -32700, 'Incomplete frame')), flush=True)
            return
        try:
            msg = decode(line)
        except (ValueError, RecursionError):
            response = error(None, -32700, 'Parse error')
        else:
            response = session.handle(msg)
        if response is not None:
            print(json.dumps(response), flush=True)


if __name__ == '__main__':
    try:
        main()
    except Exception:
        sys.exit('Samsara MCP configuration or transport failure')
