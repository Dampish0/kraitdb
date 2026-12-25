"""An idle listener is told at once, and one that doesn't read is ended.

Runs against rattleDB: notify.py [port] [user]. The last two cases rest on
rattleDB's limit of 16 MB for each session's queue, which PostgreSQL doesn't
have."""
import os
from pathlib import Path
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'e2e'))
import pgclient

addr = ('127.0.0.1', int(sys.argv[1] if len(sys.argv) > 1 else os.environ.get('RATTLEDB_PORT', '47351')))


def connect():
    return pgclient.connect(*addr, timeout=20)


def ok(c, sql):
    results = list(c.query(sql))
    assert not any(r.error for r in results), [r.error for r in results]
    return results


def heard(c):
    """Read what the server sends an idle session."""
    kind, r = c._read_message()
    assert kind == 'A', (kind, pgclient._fields(r) if kind in 'EN' else None)
    return r.int32(), r.cstring(), r.cstring()


def ended(c):
    """Skip notifications up to the FATAL error that closes the session."""
    while True:
        kind, r = c._read_message()
        if kind != 'A':
            break
    e = pgclient._fields(r)
    assert kind == 'E' and (e['S'], e['C']) == ('FATAL', '54000'), e


# Delivery to a session that sends nothing, also with timeouts armed.
with connect() as listener, connect() as sender:
    ok(listener, 'listen idle_test')
    for i, setup in enumerate(('select 1', "set idle_session_timeout = '30s'")):
        ok(listener, setup)
        for n in range(20):
            start = time.monotonic()
            ok(sender, "notify idle_test, '%d.%d'" % (i, n))
            assert heard(listener) == (sender.backend_pid, 'idle_test', '%d.%d' % (i, n))
            assert time.monotonic() - start < 2.0
    ok(listener, 'unlisten *')
    ok(sender, 'notify idle_test')
    assert not listener.query('select 1').notifications

# 24 MB of distinct payloads, in transactions of 8 MB.
FLOOD = ("select count(pg_notify('flood', %d || repeat('x', 7900) || g)) from generate_series(1, 1000) g")

# A session in a transaction block is sent nothing, so its queue fills.
with connect() as listener, connect() as sender:
    ok(listener, 'listen flood')
    ok(listener, 'begin')
    ok(listener, 'select 1')
    for batch in range(3):
        ok(sender, FLOOD % batch)
    ended(listener)

# One that stops reading slows nobody else, and is ended.
with connect() as listener, connect() as sender, connect() as reader:
    ok(listener, 'listen flood')
    ok(reader, 'listen flood')
    start = time.monotonic()
    # More than the queue and what the listener had taken to write.
    for batch in range(5):
        ok(sender, FLOOD % batch)
        assert len(ok(reader, 'select 1')) == 1
    assert time.monotonic() - start < 60.0
    # Its socket is full by now; reading again finds the queue overflowed
    # or, after the write gave up, a closed connection.
    try:
        ended(listener)
    except (pgclient.ProtocolError, ConnectionError) as error:
        assert 'timed out' not in str(error), error
    ok(sender, 'select 1')

print('idle delivery and notification queue limit passed')
