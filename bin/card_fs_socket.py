"""Bounded JSON-RPC provider and inherited-socket ov controller."""
import json
import selectors
import socket
import subprocess
import time

RECORD_BYTES = 2 * 1024 * 1024
PENDING_REQUESTS = 32


class ProviderConnection:
    def __init__(self, stream, backend):
        self.stream = stream
        self.backend = backend
        self.incoming = bytearray()
        self.outgoing = bytearray()
        self.responses = {}
        self.next_id = 0
        stream.setblocking(False)

    def send(self, message):
        record = json.dumps(dict(jsonrpc='2.0', **message), ensure_ascii=False).encode() + b'\n'
        if len(record) > RECORD_BYTES or len(self.outgoing) + len(record) > 4 * RECORD_BYTES:
            raise ValueError('provider output exceeds byte limit')
        self.outgoing.extend(record)

    def request(self, method, params):
        self.next_id += 1
        identity = 'controller:' + str(self.next_id)
        self.send(dict(id=identity, method=method, params=params))
        return identity

    def handle(self, message):
        if not isinstance(message, dict) or message.get('jsonrpc') != '2.0':
            raise ValueError('expected JSON-RPC 2.0 record')
        identity = message.get('id')
        method = message.get('method')
        if method is None:
            if isinstance(identity, str) and identity.startswith('controller:'):
                if len(self.responses) >= PENDING_REQUESTS:
                    raise ValueError('too many controller responses')
                self.responses[identity] = message
            return
        if method == 'request.cancel':
            return  # Backend operations complete synchronously and have no queued work.
        if not isinstance(identity, str) or not identity.startswith('ov:'):
            raise ValueError('provider request requires ov: identity')
        params = message.get('params')
        try:
            if not isinstance(params, dict) or params.get('provider') != 'cards':
                raise ValueError('unknown provider')
            uri = params.get('uri')
            if method == 'fs.read':
                result = self.backend.read(uri, params.get('revision'))
            elif method == 'fs.resolve':
                result = self.backend.resolve(uri, params.get('target'))
            elif method == 'fs.list':
                result = {'entries': [{'uri': entry} for entry in self.backend.entries(
                    uri, params.get('recursive', False))]}
            else:
                self.send(dict(id=identity, error=dict(code=-32601, message='unsupported read-only operation')))
                return
            self.send(dict(id=identity, result=result))
        except (OSError, ValueError, UnicodeError, TypeError) as error:
            self.send(dict(id=identity, error=dict(code=-32001, message=str(error))))

    def pump(self, wait=0.1):
        with selectors.DefaultSelector() as selector:
            selector.register(self.stream, selectors.EVENT_READ |
                              (selectors.EVENT_WRITE if self.outgoing else 0))
            events = selector.select(wait)
        for _, flags in events:
            if flags & selectors.EVENT_WRITE:
                try:
                    written = self.stream.send(self.outgoing)
                    del self.outgoing[:written]
                except BlockingIOError:
                    pass
            if flags & selectors.EVENT_READ:
                chunk = self.stream.recv(65536)
                if not chunk:
                    raise EOFError('viewer disconnected')
                self.incoming.extend(chunk)
                while b'\n' in self.incoming:
                    record, _, tail = self.incoming.partition(b'\n')
                    if len(record) > RECORD_BYTES:
                        raise ValueError('provider record exceeds byte limit')
                    self.incoming = bytearray(tail)
                    self.handle(json.loads(record))
                if len(self.incoming) > RECORD_BYTES:
                    raise ValueError('unterminated provider record exceeds byte limit')

    def await_reply(self, identity, timeout=10):
        deadline = time.monotonic() + timeout
        while identity not in self.responses:
            if time.monotonic() >= deadline:
                raise TimeoutError('viewer controller request timed out')
            self.pump(min(0.1, deadline - time.monotonic()))
        message = self.responses.pop(identity)
        if 'error' in message:
            raise ValueError(message['error'].get('message', 'viewer rejected controller request'))
        return message['result']


def initialize_params():
    return dict(version=1, providers=[dict(id='cards', schemes=['cards'],
                scopes=['cards:'], capabilities=['read', 'resolve', 'list'])],
                limits=dict(record_bytes=RECORD_BYTES, pending_requests=PENDING_REQUESTS))


def await_initial_resource(connection, snapshot, expected_uris, timeout=10):
    """Initialization registers transport; snapshots admit actual ready buffers."""
    deadline = time.monotonic() + timeout
    while True:
        frames = snapshot.get('frames', [])
        windows = frames[0].get('windows', []) if frames else []
        selected = windows[0].get('buffer') if windows else None
        if (snapshot.get('busy') is False and isinstance(selected, str) and selected and
                any(buffer.get('id') == selected and buffer.get('uri') in expected_uris
                    for buffer in snapshot.get('buffers', []))):
            return snapshot
        next_poll = min(time.monotonic() + 0.1, deadline)
        while time.monotonic() < next_poll:
            connection.pump(min(0.1, next_poll - time.monotonic()))
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError('viewer initial resource did not become ready')
        snapshot = connection.await_reply(connection.request('session.snapshot', {}), timeout=remaining)


def launch_viewer(backend, uris, binary='ov'):
    """Normal TTY belongs to ov; only provider traffic uses the socket pair."""
    if not uris:
        uris = ['cards:active/']
    for uri in uris:
        backend.canonical(uri)
    controller, viewer = socket.socketpair()
    process = None
    try:
        process = subprocess.Popen([binary, '--tui', '--frontend-fd', str(viewer.fileno()), uris[0]],
                                   pass_fds=(viewer.fileno(),))
        viewer.close()
        connection = ProviderConnection(controller, backend)
        snapshot = connection.await_reply(connection.request('session.initialize', initialize_params()))
        if len(uris) > 1:
            snapshot = await_initial_resource(connection, snapshot, {uris[0], backend.canonical(uris[0])})
        for uri in uris[1:]:
            frame = snapshot['frames'][0]
            window = frame['windows'][0]
            target = dict(session=snapshot['session'], connection=snapshot['connection'],
                          frame=frame['id'], window=window['id'], buffer=window['buffer'], uri=uri)
            connection.await_reply(connection.request('ui.open', target))
            snapshot = connection.await_reply(connection.request('session.snapshot', {}))
        next_poll = time.monotonic() + 0.5
        while process.poll() is None:
            connection.pump()
            if time.monotonic() >= next_poll:
                for change in backend.changes():
                    connection.send(dict(method='fs.changed', params=change))
                next_poll = time.monotonic() + 0.5
        return process.returncode
    except EOFError:
        return process.wait(timeout=5) if process else 1
    finally:
        controller.close()
        viewer.close()
        if process and process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
