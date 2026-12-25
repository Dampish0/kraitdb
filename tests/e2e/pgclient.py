"""A minimal PostgreSQL wire protocol (v3) client: standard library only.

It speaks just enough of the protocol to test a server end to end: the
startup handshake with trust authentication, and the simple query protocol.
It is deliberately strict: any framing or decoding error in what the server
sends raises ProtocolError, so a misbehaving server fails a test loudly
instead of producing plausible-looking output.

    import pgclient
    with pgclient.connect("127.0.0.1", 5432) as conn:
        resp = conn.query("SELECT 1 AS one; SELECT 2")
        for r in resp.results:
            print(r.columns, r.rows, r.tag, r.error)
        print(resp.notices, resp.status)

Every socket read has a timeout (10 s by default), so a hung server raises
ProtocolError instead of hanging the caller.
"""

import os
import ssl
import socket
import struct

PROTOCOL_V3 = 196608  # 3 << 16
MAX_MESSAGE = 1 << 30  # 1 GiB, the same ceiling the server enforces

AUTH_NAMES = {
    2: "KerberosV5",
    3: "CleartextPassword",
    5: "MD5Password",
    7: "GSS",
    8: "GSSContinue",
    9: "SSPI",
    10: "SASL",
    11: "SASLContinue",
    12: "SASLFinal",
}


class ProtocolError(Exception):
    """The server broke the protocol, closed the connection, or timed out."""


class AuthError(Exception):
    """The server asked for an authentication method other than trust."""


class ServerError(Exception):
    """The server sent ErrorResponse during startup (e.g. FATAL)."""

    def __init__(self, fields):
        self.fields = fields
        super().__init__("%s %s: %s" % (fields.get("S", "?"), fields.get("C", "?"),
                                        fields.get("M", "?")))


class Result:
    """The outcome of one statement inside a Query message.

    Exactly one of `tag`, `empty`, `error` describes how it ended:
      columns  [(name, type_oid)] from RowDescription, or None
      rows     [[str | None, ...]] from DataRow (text format)
      tag      CommandComplete text, e.g. "SELECT 2", or None
      empty    True for EmptyQueryResponse
      error    dict of ErrorResponse fields, e.g. {'S':'ERROR','C':'42P01',...}
      notices  [dict] NoticeResponses that arrived while this statement ran
    """

    __slots__ = ("columns", "column_info", "rows", "tag", "empty", "error", "notices")

    def __init__(self):
        self.columns = None
        self.column_info = None  # full RowDescription fields, for debugging
        self.rows = []
        self.tag = None
        self.empty = False
        self.error = None
        self.notices = []

    def __repr__(self):
        return "Result(columns=%r, rows=%r, tag=%r, empty=%r, error=%r, notices=%r)" % (
            self.columns, self.rows, self.tag, self.empty, self.error, self.notices)


class QueryResponse:
    """Everything one simple Query message produced, up to ReadyForQuery."""

    __slots__ = ("results", "notices", "status", "notifications")

    def __init__(self, results, notices, status, notifications):
        self.notifications = notifications  # [(sender pid, channel, payload)]
        self.results = results  # [Result], one per statement that ran
        self.notices = notices  # [dict], all notices, in arrival order
        self.status = status    # transaction status: 'I', 'T' or 'E'

    def __iter__(self):
        return iter(self.results)

    def __len__(self):
        return len(self.results)

    def __getitem__(self, i):
        return self.results[i]

    def __repr__(self):
        return "QueryResponse(results=%r, notices=%r, status=%r)" % (
            self.results, self.notices, self.status)


class _Reader:
    """Cursor over one message body; every read is bounds checked."""

    def __init__(self, kind, body):
        self.kind = kind
        self.body = body
        self.pos = 0

    def _take(self, n):
        if self.pos + n > len(self.body):
            raise ProtocolError("message %r truncated: wanted %d bytes at offset %d of %d"
                                % (self.kind, n, self.pos, len(self.body)))
        b = self.body[self.pos:self.pos + n]
        self.pos += n
        return b

    def int16(self):
        return struct.unpack("!h", self._take(2))[0]

    def int32(self):
        return struct.unpack("!i", self._take(4))[0]

    def uint32(self):
        return struct.unpack("!I", self._take(4))[0]

    def byte(self):
        return self._take(1)

    def bytes(self, n):
        return self._take(n)

    def cstring(self):
        end = self.body.find(b"\x00", self.pos)
        if end < 0:
            raise ProtocolError("message %r: unterminated string at offset %d"
                                % (self.kind, self.pos))
        s = self.body[self.pos:end]
        self.pos = end + 1
        return _decode(s)

    def done(self):
        if self.pos != len(self.body):
            raise ProtocolError("message %r: %d trailing bytes"
                                % (self.kind, len(self.body) - self.pos))


def _decode(b):
    # Invalid UTF-8 from the server is a bug worth seeing: show it as \xNN.
    return b.decode("utf-8", "backslashreplace")


def _fields(r):
    """ErrorResponse / NoticeResponse body: (code byte, cstring)* then \\0."""
    out = {}
    while True:
        code = r.byte()
        if code == b"\x00":
            break
        out[code.decode("ascii", "backslashreplace")] = r.cstring()
    r.done()
    return out


class Connection:
    def __init__(self, sock, timeout):
        self.sock = sock
        self.timeout = timeout
        self.parameters = {}      # ParameterStatus name -> value
        self.backend_pid = None   # from BackendKeyData
        self.backend_key = None
        self.startup_notices = []
        self.status = None        # last ReadyForQuery status byte
        self._buf = b""
        self.closed = False

    # -- low level ---------------------------------------------------------

    def _recv_exact(self, n):
        while len(self._buf) < n:
            try:
                chunk = self.sock.recv(max(65536, n - len(self._buf)))
            except socket.timeout:
                raise ProtocolError("timed out after %ss waiting for the server" % self.timeout)
            except OSError as e:
                raise ProtocolError("connection error: %s" % e)
            if not chunk:
                raise ProtocolError("server closed the connection")
            self._buf += chunk
        out, self._buf = self._buf[:n], self._buf[n:]
        return out

    def _read_message(self):
        header = self._recv_exact(5)
        kind = header[:1]
        length = struct.unpack("!I", header[1:])[0]
        if length < 4 or length > MAX_MESSAGE:
            raise ProtocolError("message %r has invalid length %d" % (kind, length))
        body = self._recv_exact(length - 4)
        return kind.decode("ascii", "backslashreplace"), _Reader(kind, body)

    def _send(self, kind, payload):
        try:
            self.sock.sendall(kind + struct.pack("!I", len(payload) + 4) + payload)
        except OSError as e:
            raise ProtocolError("send failed: %s" % e)

    # -- startup ------------------------------------------------------------

    def _startup(self, user, database, extra):
        params = [("user", user), ("database", database)] + list(extra.items())
        payload = struct.pack("!I", PROTOCOL_V3)
        for k, v in params:
            payload += k.encode() + b"\x00" + v.encode() + b"\x00"
        payload += b"\x00"
        try:
            self.sock.sendall(struct.pack("!I", len(payload) + 4) + payload)
        except OSError as e:
            raise ProtocolError("send failed: %s" % e)

        authed = False
        while True:
            kind, r = self._read_message()
            if kind == "R":
                code = r.int32()
                if code != 0:
                    name = AUTH_NAMES.get(code, "unknown method %d" % code)
                    if code == 10:
                        mechs = []
                        while True:
                            m = r.cstring()
                            if not m:
                                break
                            mechs.append(m)
                        name += " (%s)" % ", ".join(mechs)
                    raise AuthError("server requested %s authentication; this client "
                                    "only supports trust (AuthenticationOk)" % name)
                r.done()
                authed = True
            elif kind == "S":
                name = r.cstring()
                value = r.cstring()
                r.done()
                self.parameters[name] = value
            elif kind == "K":
                self.backend_pid = r.int32()
                self.backend_key = r.uint32()
                r.done()
            elif kind == "N":
                self.startup_notices.append(_fields(r))
            elif kind == "E":
                raise ServerError(_fields(r))
            elif kind == "v":
                minor = r.int32()
                n = r.int32()
                opts = [r.cstring() for _ in range(n)]
                r.done()
                raise ProtocolError("server sent NegotiateProtocolVersion (minor %d, "
                                    "unrecognized options %r)" % (minor, opts))
            elif kind == "Z":
                status = r.byte().decode("ascii", "backslashreplace")
                r.done()
                if not authed:
                    raise ProtocolError("ReadyForQuery before AuthenticationOk")
                self.status = status
                return
            else:
                raise ProtocolError("unexpected message %r during startup" % kind)

    # -- queries -------------------------------------------------------------

    def query(self, sql):
        """Send one simple Query message; read everything up to ReadyForQuery."""
        if self.closed:
            raise ProtocolError("connection is closed")
        self._send(b"Q", sql.encode("utf-8") + b"\x00")
        results = []
        notices = []
        notifications = []
        cur = None
        while True:
            kind, r = self._read_message()
            if kind == "Z":
                status = r.byte().decode("ascii", "backslashreplace")
                r.done()
                if status not in ("I", "T", "E"):
                    raise ProtocolError("ReadyForQuery with bad status %r" % status)
                if cur is not None:
                    # Only notices are left (e.g. one sent after the last
                    # statement finished): attach them to the last result.
                    if cur.columns is not None or cur.rows:
                        raise ProtocolError("RowDescription/DataRow without CommandComplete")
                    if results:
                        results[-1].notices.extend(cur.notices)
                    else:
                        results.append(cur)
                self.status = status
                return QueryResponse(results, notices, status, notifications)
            if kind == "S":  # ParameterStatus may arrive at any time
                name = r.cstring()
                value = r.cstring()
                r.done()
                self.parameters[name] = value
                continue
            if kind == "A":  # NotificationResponse
                notifications.append((r.int32(), r.cstring(), r.cstring()))
                r.done()
                continue
            if cur is None:
                cur = Result()
            if kind == "N":
                n = _fields(r)
                cur.notices.append(n)
                notices.append(n)
            elif kind == "T":
                if cur.columns is not None:
                    raise ProtocolError("second RowDescription in one statement")
                count = r.int16()
                if count < 0:
                    raise ProtocolError("RowDescription with negative field count")
                cols, info = [], []
                for _ in range(count):
                    name = r.cstring()
                    table_oid = r.uint32()
                    attnum = r.int16()
                    type_oid = r.uint32()
                    typlen = r.int16()
                    typmod = r.int32()
                    fmt = r.int16()
                    if fmt != 0:
                        raise ProtocolError("column %r uses format %d, expected text (0)"
                                            % (name, fmt))
                    cols.append((name, type_oid))
                    info.append(dict(name=name, table_oid=table_oid, attnum=attnum,
                                     type_oid=type_oid, typlen=typlen, typmod=typmod))
                r.done()
                cur.columns = cols
                cur.column_info = info
            elif kind == "D":
                if cur.columns is None:
                    raise ProtocolError("DataRow before RowDescription")
                count = r.int16()
                if count != len(cur.columns):
                    raise ProtocolError("DataRow has %d values, RowDescription has %d columns"
                                        % (count, len(cur.columns)))
                row = []
                for _ in range(count):
                    n = r.int32()
                    if n == -1:
                        row.append(None)
                    elif n < 0:
                        raise ProtocolError("DataRow value with length %d" % n)
                    else:
                        row.append(_decode(r.bytes(n)))
                r.done()
                cur.rows.append(row)
            elif kind == "C":
                cur.tag = r.cstring()
                r.done()
                results.append(cur)
                cur = None
            elif kind == "I":
                r.done()
                if cur.columns is not None or cur.rows:
                    raise ProtocolError("EmptyQueryResponse after RowDescription/DataRow")
                cur.empty = True
                results.append(cur)
                cur = None
            elif kind == "E":
                cur.error = _fields(r)
                results.append(cur)
                cur = None
            else:
                raise ProtocolError("unexpected message %r during simple query" % kind)

    def close(self):
        if self.closed:
            return
        self.closed = True
        try:
            self._send(b"X", b"")
        except ProtocolError:
            pass
        try:
            self.sock.close()
        except OSError:
            pass

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


def transport(addr, timeout):
    sock = socket.create_connection(addr, timeout=timeout)
    root = os.environ.get("RATTLEDB_TEST_TLS_CA")
    if not root:
        return sock
    try:
        sock.sendall(struct.pack("!II", 8, 80877103))
        if sock.recv(1) != b"S":
            raise ProtocolError("TLS refused")
        ctx = ssl.create_default_context(cafile=root)
        ctx.minimum_version = ssl.TLSVersion.TLSv1_3
        return ctx.wrap_socket(sock, server_hostname=addr[0])
    except BaseException:
        sock.close()
        raise


def connect(host, port, user="rattledb", database="rattledb", timeout=10.0, **params):
    """Open a connection, run the startup handshake and trust auth.

    Extra keyword arguments become startup parameters (e.g.
    application_name="e2e"). Raises AuthError if the server wants a password,
    ServerError if it rejects the startup, ProtocolError on anything else.
    """
    try:
        sock = transport((host, int(port)), timeout)
    except OSError as e:
        raise ProtocolError("cannot connect to %s:%s: %s" % (host, port, e))
    sock.settimeout(timeout)
    try:
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    except OSError:
        pass
    conn = Connection(sock, timeout)
    try:
        conn._startup(user, database, params)
    except BaseException:
        conn.closed = True
        sock.close()
        raise
    return conn
