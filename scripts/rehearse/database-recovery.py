"""Exercise the real server through a disposable TCP relay and a disk store.

No argument: the short breaks, a slow database and lost replies (two minutes).
--nightly: those and the long nights: a restart that takes 40 seconds, five
minutes away and a 40 second freeze. A number alone is one stop of so many
seconds. --measure: how a plain list is served, and how often the server asks
the database whether it is there."""
import base64
import concurrent.futures
import http.client
import json
import os
import secrets
import select
import signal
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
from pathlib import Path
from time import monotonic, sleep

HOST = '127.0.0.1'
SURREAL = os.environ.get('SURREAL') or subprocess.check_output(
    ['bash', 'scripts/surreal-pinned.sh'], text=True).strip()
SERVER = os.environ.get('XLARGE_BIN', 'target/debug/xlarge-server')
PASSWORD = secrets.token_hex(24)
OWNER = dict(email='owner@example.com', password=secrets.token_hex(16))


def port():
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        return sock.getsockname()[1]


def request(address, path, data=None, headers=None, timeout=6):
    conn = http.client.HTTPConnection(HOST, address, timeout=timeout)
    try:
        conn.request('POST' if data else 'GET', path, data, headers or {})
        response = conn.getresponse()
        return response.status, response.read().decode(errors='replace')
    finally:
        conn.close()


def wait_ready(process, address):
    for _ in range(600):
        assert process.poll() is None, 'process exited'
        try:
            if request(address, '/health', timeout=3)[0] == 200:
                return
        except OSError:
            pass
        sleep(.2)
    raise TimeoutError('startup')


def sql(text):
    auth = base64.b64encode(f'root:{PASSWORD}'.encode()).decode()
    status, data = request(db_port, '/sql', text, {
        'Authorization': 'Basic ' + auth, 'Accept': 'application/json',
        'surreal-ns': 'yerly', 'surreal-db': 't_warm'})
    assert status == 200, status
    result = json.loads(data)[-1]
    assert result['status'] == 'OK', result
    return result['result']


def start_db():
    global db
    db = subprocess.Popen([SURREAL, 'start', '--user', 'root', '--pass', PASSWORD,
                           '--bind', f'{HOST}:{db_port}', 'surrealkv://' + work + '/store',
                           '--allow-origin', f'http://{HOST}:{db_port}'],
                          stdout=log, stderr=log)
    wait_ready(db, db_port)


def server(*args):
    return subprocess.Popen([SERVER, '--db', endpoint, *args], env=env,
                            stdout=log, stderr=log)


def action(tenant, name, context, key=None, timeout=40):
    auth = headers(tenant)
    if key:
        auth['Idempotency-Key'] = key
    return request(web, '/api/v1/action', json.dumps(dict(
        surfaceId='', action=name, context=context)), auth, timeout)


def headers(tenant):
    h = {'Host': tenant + '.d.test', 'Content-Type': 'application/json'}
    if tenant in tokens:
        h['Authorization'] = 'Bearer ' + tokens[tenant]
    return h


def login(tenant):
    status, body = action(tenant, 'auth.sign_in', OWNER)
    assert status == 200, body
    tokens[tenant] = json.loads(body)['token']


def open_events():
    ended.clear()
    received.clear()
    conn = http.client.HTTPConnection(HOST, web, timeout=45)
    status, body = action('warm', 'notify.ticket', {})
    assert status == 200, body
    ticket = json.loads(body)['ticket']
    conn.request('GET', '/api/v1/events?ticket=' + ticket, headers={'Host': 'warm.d.test'})
    stream = conn.getresponse()
    assert stream.status == 200, stream.status

    def listen():
        for line in stream:
            if b'restored' in line:
                received.set()
        print('SSE EOF', flush=True)
        ended.set()

    threading.Thread(target=listen, daemon=True).start()


class Relay(socketserver.BaseRequestHandler):
    def handle(self):
        upstream = None
        client = self.request
        try:
            with socket.create_connection((HOST, db_port)) as upstream:
                sockets.update([client, upstream])
                if disconnected.is_set():
                    return
                for sock in (upstream, client):
                    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                frames = bytearray()
                handshake = True
                while True:
                    for source in select.select([client, upstream], [], [])[0]:
                        data = source.recv(65536)
                        if not data:
                            return
                        if source is upstream:
                            hold_back()
                            client.sendall(data)
                        else:
                            frames.extend(data)
                            if handshake:
                                upstream.sendall(data)
                                data = b''
                                end = frames.find(b'\r\n\r\n')
                                if end < 0:
                                    continue
                                del frames[:end + 4]
                                handshake = False
                            found = partner_write(frames)
                            if found and freezing.is_set():
                                # The write arrives at a database that has stopped.
                                freezing.clear()
                                db.send_signal(signal.SIGSTOP)
                                frozen.set()
                                upstream.sendall(data)
                                continue
                            upstream.sendall(data)
                            if found:
                                if armed.is_set():
                                    # Kill after forwarding CREATE but before its reply.
                                    db.kill()
                                    armed.clear()
                                    killed.set()
                                    return
                                if lose_reply.is_set():
                                    # Wait for the commit, then discard its answer.
                                    deadline = monotonic() + 5
                                    while not sql("SELECT VALUE id FROM partner WHERE name='"
                                                  + lost_name + "'"):
                                        if monotonic() > deadline:
                                            return
                                        sleep(.01)
                                    lose_reply.clear()
                                    return
        except OSError:
            pass
        finally:
            sockets.discard(client)
            sockets.discard(upstream)


def hold_back():
    """A busy database: nothing for four seconds, then everything at once."""
    while slow.is_set():
        left = 4 - (monotonic() - slow_since) % 4.5
        if left <= 0:
            return
        sleep(min(left, .1))
    sleep(delay)


def partner_write(frames):
    # TCP reads can split a WebSocket frame or contain several of them.
    matched = False
    while len(frames) >= 2:
        size = frames[1] & 127
        offset = {126: 4, 127: 10}.get(size, 2)
        if len(frames) < offset + 4:
            break
        if offset > 2:
            size = int.from_bytes(frames[2:offset], 'big')
        end = offset + 4 + size
        if len(frames) < end:
            break
        if counting.is_set() or freezing.is_set() or armed.is_set() or lose_reply.is_set():
            mask = frames[offset:offset+4]
            body = bytes(b ^ mask[i % 4] for i, b in enumerate(frames[offset+4:end]))
            if b'RETURN true' in body:
                asks.append(monotonic())
            if b'Interrupted' in body and b'CREATE' in body and b'partner' in body:
                matched = True
        del frames[:end]
    return matched


def measure(label, tenant, operation, key=None):
    before = monotonic()
    try:
        if operation == 'health':
            status, body = request(web, '/health')
        elif operation == 'report':
            status, body = request(web, '/api/v1/export/partners.list?shape=pdf',
                                   headers=headers(tenant), timeout=40)
        elif operation == 'read':
            status, body = action(tenant, 'partners.list', {})
        else:
            status, body = action(tenant, 'partners.create', {'name': label + tenant}, key)
    except (OSError, http.client.HTTPException) as err:
        status, body = 0, str(err)
    elapsed = monotonic() - before
    detail = body[:160] if status != 200 or operation == 'health' else ''
    if status == 200 and operation == 'report':
        assert len(body) > 500, body
    print(f'{label} {tenant} {operation} {status} {elapsed:.3f}s {detail}', flush=True)
    return status, body, elapsed


def batch(label):
    return [pool.submit(measure, label, name, op)
            for name, op in [('warm', 'health')] + [
                (t, o) for t in tokens for o in ['read', 'write']]]


def exercise(fault, pause):
    print('testing', fault, flush=True)
    if fault == 'missing':
        sql('REMOVE USER appserver ON ROOT')
    if fault == 'kill':
        armed.set()
        interrupted = pool.submit(measure, 'Interrupted', 'warm', 'write')
        assert killed.wait(6), 'did not intercept the partner write'
        db.wait(timeout=5)
    elif fault == 'freeze':
        db.send_signal(signal.SIGSTOP)
    elif fault == 'cut':
        disconnected.set()
        for sock in sockets.copy():
            try:
                sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
    else:
        db.terminate()
        db.wait(timeout=15)
    if fault == 'missing':
        start_db()

    down = batch('down' + fault)
    sleep(pause)
    if fault == 'freeze':
        db.send_signal(signal.SIGCONT)
    elif fault == 'cut':
        disconnected.clear()
    elif fault == 'missing':
        define_user()
    else:
        start_db()
    restored = monotonic()
    for i, task in enumerate(down):
        status, body, elapsed = task.result()
        operation = 'health' if i == 0 else ['read', 'write'][(i - 1) % 2]
        # A refused connection says so at once. Only silence takes ten seconds.
        most = 14 if fault == 'freeze' else 6
        assert elapsed < most, (fault, status, elapsed, body[:100])
        code = None
        if status == 200:
            # Asked just before, and answered after a break this short.
            assert pause < 5, (fault, operation)
        elif operation == 'health':
            assert (status, body) == (503, 'the database does not answer'), body
        else:
            code = json.loads(body)['code']
            told = ['db.refused_sign_in'] if fault == 'missing' else []
            told += ['db.unreachable'] + ['db.outcome_unknown'] * (operation == 'write')
            assert status == 503 and code in told, (fault, operation, status, body)
        if operation == 'write':
            tenant = list(tokens)[(i - 1) // 2]
            saved['down' + fault + tenant] = {
                None: [1], 'db.outcome_unknown': [0, 1]}.get(code, [0])
    if fault == 'kill':
        status, body, elapsed = interrupted.result()
        assert status == 503 and json.loads(body)['code'] == 'db.outcome_unknown', body
        assert elapsed < 6

    while measure('probe', 'warm', 'health')[0] != 200:
        assert monotonic() - restored < 5, 'health stayed down'
        sleep(.2)
    for task in batch('up' + fault):
        status, body, _ = task.result()
        assert status == 200, (fault, status, body[:100])
    assert monotonic() - restored < 6, 'slow recovery'
    # Like the web client, get a new single-use ticket after EOF.
    if fault != 'freeze':
        assert ended.wait(3), 'a dead stream stayed open'
    if ended.is_set():
        open_events()
    received.clear()
    sql("CREATE notification SET role='owner', level='info', code='restored'")
    assert received.wait(5), 'no event after recovery'
    print(f'{fault} everything is back {monotonic() - restored:.3f}s', flush=True)
    if pause > 30:
        jobs_go_on(restored)


def jobs_go_on(since):
    # The scheduler looks every 15 seconds. Make its next pass observable.
    before = runs()
    sql("UPDATE type::record('job','events.drain') SET next_run_at=time::now()")
    deadline = monotonic() + 22
    while runs() <= before:
        assert monotonic() < deadline, 'the scheduler did not resume'
        sleep(.5)
    print(f'the jobs ran {monotonic() - since:.3f}s', flush=True)


def busy():
    """A database that answers every few seconds is slow, and nothing is cut."""
    global slow_since
    print('testing a slow database', flush=True)
    sleep(2.5)  # nobody has just heard it answer
    slow_since = monotonic()
    slow.set()
    tasks = [pool.submit(measure, 'slow', 'warm', operation)
             for operation in ('write', 'read', 'report')]
    measure('slow', 'warm', 'health')
    results = [task.result() for task in tasks]
    slow.clear()
    for status, body, _ in results:
        assert status == 200, (status, body[:100])


def frozen_write():
    """A write with a key is under way when the database freezes."""
    freezing.set()
    write = pool.submit(measure, 'InterruptedFrozen', 'warm', 'write', 'frozen')
    assert frozen.wait(10), 'did not intercept the partner write'
    status, body, elapsed = write.result()
    # What the relay kept is what the frozen database reads when it wakes.
    db.send_signal(signal.SIGCONT)
    assert status == 503 and json.loads(body)['code'] == 'db.outcome_unknown', body
    assert elapsed < 14, elapsed
    deadline = monotonic() + 10
    while True:
        status, body, _ = measure('InterruptedFrozen', 'warm', 'write', 'frozen')
        if status == 200:
            break
        assert monotonic() < deadline, body
        sleep(.5)
    assert json.loads(body)['repeated'] is True, body


def measured():
    """Requests a second and p95 of a plain list, eight at a time."""
    global delay
    for delay in (0, .002):
        asks.clear()
        counting.set()
        times = []

        def ask(_):
            before = monotonic()
            assert action('warm', 'partners.list', {})[0] == 200
            times.append(monotonic() - before)

        with concurrent.futures.ThreadPoolExecutor(8) as people:
            list(people.map(ask, range(80)))
            times.clear()
            asks.clear()
            started = monotonic()
            list(people.map(ask, range(800)))
        took = monotonic() - started
        counting.clear()
        times.sort()
        print(f'list, answers {delay * 1000:.0f} ms late: {800 / took:.1f} a second, '
              f'p50 {times[400] * 1000:.0f} ms, p95 {times[760] * 1000:.0f} ms, '
              f'{len(asks)} asks in {took:.1f} s', flush=True)


def runs():
    return sql("SELECT VALUE runs FROM job WHERE id=type::record('job','events.drain')")[0]


def define_user():
    sql(f"DEFINE USER appserver ON ROOT PASSWORD '{PASSWORD}' ROLES OWNER")


def run():
    global endpoint, app, lost_name
    start_db()
    define_user()
    endpoint = f'ws://{HOST}:{db_port}'
    password = Path(work) / 'password'
    password.write_text(OWNER['password'])
    for tenant in ('warm', 'cold'):
        with server('admin', 'tenant', 'create', '--tenant', tenant, '--owner',
                    OWNER['email'], '--owner-password-file', str(password)) as cli:
            try:
                assert cli.wait(timeout=300) == 0, tenant
            finally:
                if cli.poll() is None:
                    cli.kill()

    # Obtain a valid session without warming the second workspace on
    # the process under test. Its first request arrives during the break.
    app = server('serve', '--tenant', 'cold', '--port', str(web))
    wait_ready(app, web)
    login('cold')
    app.kill()
    app.wait()
    endpoint = f'ws://{HOST}:{relay.server_address[1]}'
    app = server('serve', '--domain', 'd.test', '--port', str(web))
    wait_ready(app, web)
    login('warm')
    assert measure('before', 'warm', 'read')[0] == 200
    assert measure('before', 'warm', 'write')[0] == 200
    if '--measure' in sys.argv:
        return measured()
    counting.set()
    for _ in range(50):
        assert action('warm', 'partners.list', {})[0] == 200
    counting.clear()
    assert len(asks) < 25, f'{len(asks)} asks for 50 lists'
    open_events()
    cases = [('2', 2), ('kill', 2), ('cut', 3), ('missing', 4)]
    if '--nightly' in sys.argv:
        cases += [('40', 40), ('300', 300), ('freeze', 40)]
    asked = [(seconds, int(seconds)) for seconds in sys.argv[1:] if seconds.isdigit()]
    for fault, pause in asked or cases:
        exercise(fault, pause)
    cases = asked or cases

    if not asked:
        busy()
        frozen_write()
        for label, key in [('InterruptedAfterCommit', None), ('InterruptedKeyed', 'same')]:
            lost_name = label + 'warm'
            lose_reply.set()
            status, body, _ = measure(label, 'warm', 'write', key)
            assert not lose_reply.is_set(), 'the relay missed the write'
            assert status == 503 and json.loads(body)['code'] == 'db.outcome_unknown', body
        status, body, _ = measure('InterruptedKeyed', 'warm', 'write', 'same')
        assert status == 409 and json.loads(body)['code'] == 'once.in_flight', body

    jobs_go_on(monotonic())
    for tenant in tokens:
        rows = sql(f"USE DB t_{tenant}; SELECT VALUE name FROM partner")
        # What a person was told is what became of the write.
        for name, times in saved.items():
            if name.endswith(tenant):
                assert rows.count(name) in times, (name, times, rows)
        if tenant == 'warm' and not asked:
            assert rows.count('InterruptedFrozenwarm') == 1, rows
            assert rows.count('Interruptedwarm') <= 1, rows
            assert rows.count('InterruptedAfterCommitwarm') == 1, rows
            assert rows.count('InterruptedKeyedwarm') == 1, rows
        for fault, _ in cases:
            assert rows.count('up' + fault + tenant) == 1, rows


if __name__ == '__main__':
    version = subprocess.check_output([SURREAL, 'version'], text=True)
    assert version.startswith('4.1.5 '), version
    print(version, flush=True)
    db_port, web = port(), port()
    db = app = None
    tokens = {}
    sockets = set()
    lose_reply = threading.Event()
    disconnected, armed, killed, received, ended = [threading.Event() for _ in range(5)]
    slow, freezing, frozen, counting = [threading.Event() for _ in range(4)]
    asks, saved = [], {}
    delay = slow_since = 0
    with tempfile.TemporaryDirectory() as work, socketserver.ThreadingTCPServer(
            (HOST, 0), Relay) as relay, concurrent.futures.ThreadPoolExecutor(12) as pool:
        env = dict(os.environ, XLARGE_DB_USER='appserver', XLARGE_DB_PASS=PASSWORD,
                   XLARGE_FILES=work + '/files', XLARGE_GUARD='on',
                   # A debug build's sign-in overflows the default stack.
                   RUST_MIN_STACK='16777216')
        relay.daemon_threads = True
        threading.Thread(target=relay.serve_forever, daemon=True).start()
        with open(work + '/log', 'w+') as log:
            try:
                run()
            except Exception:
                log.seek(0)
                print(log.read()[-1600:].replace(PASSWORD, '[redacted]'))
                raise
            finally:
                for child in (app, db):
                    if child and child.poll() is None:
                        child.kill()
                        child.wait()
