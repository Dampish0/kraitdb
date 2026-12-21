"""Send the same out-of-band request as psql on Ctrl-C."""
import os
from pathlib import Path
import select
import socket
import struct
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'e2e'))
import pgclient


def cancel(conn, key):
    with pgclient.transport(addr, timeout=5) as sock:
        sock.sendall(struct.pack('!IIII', 16, 80877102, conn.backend_pid, key))
        assert sock.recv(1) == b''


addr = ('127.0.0.1', int(sys.argv[1] if len(sys.argv) > 1 else os.environ.get("KRAIT_PORT", "47351")))
with pgclient.connect(*addr, timeout=30) as c:
    c.query('drop table if exists proto_cancel')
    assert c.query('create table proto_cancel(i int)')[0].tag == 'CREATE TABLE'
    try:
        for i in range(0, 5000, 500):
            values = ','.join('(%s)' % j for j in range(i, i + 500))
            assert c.query('insert into proto_cancel values ' + values)[0].tag == 'INSERT 0 500'
        c._send(b'Q', b'select count(*) from proto_cancel x where (select count(*) from proto_cancel y where y.i=x.i)>0\0')
        time.sleep(0.03)
        cancel(c, c.backend_key ^ 1)
        assert not select.select([c.sock], [], [], 0.02)[0], 'wrong key interrupted statement'
        cancel(c, c.backend_key)
        error = None
        while True:
            kind, body = c._read_message()
            if kind == 'E':
                error = pgclient._fields(body)
            if kind == 'Z':
                assert body.body == b'I'
                break
        assert error and error['C'] == '57014' and error['M'] == 'canceling statement due to user request', error
        cancel(c, c.backend_key)
        assert c.query('select 42')[0].rows == [['42']]
        c._send(b'Q', b'do $$ begin loop null; end loop; end $$\0')
        time.sleep(0.05)
        cancel(c, c.backend_key)
        kind, body = c._read_message()
        assert kind == 'E' and pgclient._fields(body)['C'] == '57014'
        kind, body = c._read_message()
        assert kind == 'Z' and body.body == b'I'
        assert c.query('select 43')[0].rows == [['43']]
        assert c.query("set statement_timeout='5ms'")[0].tag == 'SET'
        error = c.query("select count(*) from generate_series(1,1000000) as g")[0].error
        assert error and error['C'] == '57014' and error['M'] == 'canceling statement due to statement timeout', error
        error = c.query("do $$ begin loop null; end loop; end $$")[0].error
        assert error and error['C'] == '57014' and error['M'] == 'canceling statement due to statement timeout', error
        assert c.query('reset statement_timeout')[0].tag == 'RESET'
        c._send(b'Q', b'with recursive loop(i) as (select 1 union all select i+1 from loop) select count(*) from loop\0')
        time.sleep(0.03)
        cancel(c, c.backend_key)
        error = None
        while True:
            kind, body = c._read_message()
            if kind == 'E':
                error = pgclient._fields(body)
            if kind == 'Z':
                assert body.body == b'I'
                break
        assert error and error['C'] == '57014', error
        assert c.query('select 42')[0].rows == [['42']]
        with pgclient.connect(*addr, timeout=5) as holder:
            assert holder.query("begin; select i from proto_cancel where i=0 for update").status == "T"
            c._send(b'Q', b'update proto_cancel set i=-1 where i=0\0')
            assert not select.select([c.sock], [], [], .08)[0]
            cancel(c, c.backend_key)
            kind, body = c._read_message()
            assert kind == "E" and pgclient._fields(body)["C"] == "57014"
            kind, body = c._read_message()
            assert kind == "Z" and body.body == b"I"
            assert holder.query("commit").status == "I"
            assert c.query("select i from proto_cancel where i=0 for update nowait")[0].rows == [["0"]]
        print('SELECT, PL/pgSQL, recursive and lock cancellation, timeout and reuse passed')
    finally:
        c.query('drop table proto_cancel')
