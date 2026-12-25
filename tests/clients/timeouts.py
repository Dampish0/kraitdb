"""Idle and transaction timeouts end the session as PostgreSQL's do.

Runs unchanged against PostgreSQL 17: timeouts.py [port] [user]."""
import os
from pathlib import Path
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'e2e'))
import pgclient

addr = ('127.0.0.1', int(sys.argv[1] if len(sys.argv) > 1 else os.environ.get('RATTLEDB_PORT', '47351')))


def ended(c, code, message, least=0.0, most=5.0):
    """The server sends this FATAL error by itself, then closes."""
    start = time.monotonic()
    kind, body = c._read_message()
    took = time.monotonic() - start
    e = pgclient._fields(body)
    assert kind == 'E' and (e['S'], e['C'], e['M']) == ('FATAL', code, message), e
    assert least <= took <= most, took
    try:
        rest = c.sock.recv(1)
    except ConnectionError:
        rest = b''
    assert rest == b'', rest


def ok(results):
    results = list(results)
    assert not any(r.error for r in results), [r.error for r in results]
    return results


IDLE = ('57P05', 'terminating connection due to idle-session timeout')
IN_TRANSACTION = ('25P03', 'terminating connection due to idle-in-transaction timeout')
TRANSACTION = ('25P04', 'terminating connection due to transaction timeout')


def connect():
    return pgclient.connect(*addr, timeout=10)


# Outside a transaction only idle_session_timeout counts, from the last reply on.
with connect() as c:
    ok(c.query("set idle_in_transaction_session_timeout = '50ms'"))
    ok(c.query("set idle_session_timeout = '400ms'"))
    for _ in range(3):
        time.sleep(0.2)
        ok(c.query('select 1'))
    ended(c, *IDLE, 0.3)

# Inside one it is the other way round, and the work is rolled back.
with connect() as c, connect() as other:
    ok(c.query('drop table if exists timeout_t'))
    ok(c.query('create table timeout_t (i int)'))
    ok(c.query("set idle_session_timeout = '50ms'; set idle_in_transaction_session_timeout = '300ms'; begin"))
    ok(c.query('insert into timeout_t values (1)'))
    time.sleep(0.15)
    ok(c.query('insert into timeout_t values (2)'))
    ended(c, *IN_TRANSACTION, 0.2)
    assert ok(other.query('select count(*) from timeout_t'))[0].rows == [['0']]
    ok(other.query('alter table timeout_t add j int'))
    # A failed transaction is still one.
    ok(other.query("set idle_in_transaction_session_timeout = '200ms'"))
    ok(other.query('begin'))
    assert other.query('select 1/0')[0].error
    ended(other, *IN_TRANSACTION, 0.1)

# transaction_timeout counts from the start of the transaction, busy or idle.
with connect() as c:
    ok(c.query("set transaction_timeout = '400ms'"))
    for _ in range(3):
        time.sleep(0.2)
        ok(c.query('select 1'))
    ok(c.query('begin'))
    time.sleep(0.2)
    ok(c.query('select 1'))
    ended(c, *TRANSACTION, 0.05, 0.4)
with connect() as c:
    ok(c.query("set transaction_timeout = '100ms'"))
    c._send(b'Q', b'do $$ begin loop null; end loop; end $$\0')
    ended(c, *TRANSACTION, 0.05)

# Each transaction of a procedure or DO block has its own time.
with connect() as c:
    ok(c.query("set transaction_timeout = '300ms'"))
    ok(c.query('do $$ begin for i in 1..4 loop perform pg_sleep(0.12); commit; end loop; end $$'))
    c._send(b'Q', b'do $$ begin commit; loop null; end loop; end $$\0')
    ended(c, *TRANSACTION, 0.2)

# Set inside a transaction it starts then, and 0 stops it. A shorter
# statement_timeout only cancels the statement.
with connect() as c:
    ok(c.query('begin'))
    ok(c.query("set local transaction_timeout = '200ms'"))
    ok(c.query('set local transaction_timeout = 0'))
    time.sleep(0.3)
    ok(c.query('commit'))
    ok(c.query("begin; set local transaction_timeout = '10s'; set local statement_timeout = '50ms'"))
    error = c.query('do $$ begin loop null; end loop; end $$')[0].error
    assert error['C'] == '57014' and error['M'] == 'canceling statement due to statement timeout', error
    ok(c.query('rollback'))
    ok(c.query('begin'))
    ok(c.query("set local transaction_timeout = '200ms'"))
    ended(c, *TRANSACTION, 0.1)

with connect() as c:
    ok(c.query('drop table timeout_t'))
print('idle session, idle transaction and transaction timeouts passed')
