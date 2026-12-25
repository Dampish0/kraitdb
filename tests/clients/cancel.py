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


addr = ('127.0.0.1', int(sys.argv[1] if len(sys.argv) > 1 else os.environ.get("RATTLEDB_PORT", "47351")))
with pgclient.connect(*addr, timeout=30) as c:
    c.query('drop table if exists proto_cancel')
    assert c.query('create table proto_cancel(i int)')[0].tag == 'CREATE TABLE'
    try:
        for i in range(0, 5000, 500):
            values = ','.join('(%s)' % j for j in range(i, i + 500))
            assert c.query('insert into proto_cancel values ' + values)[0].tag == 'INSERT 0 500'
        c._send(b'Q', b'select count(*) from proto_cancel x where (select count(*) from proto_cancel y where y.i<=x.i)>0\0')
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
        # VACUUM and ANALYZE honour statement_timeout and cancel (57014) and leave nothing behind.
        assert c.query('create table proto_stat as select g as i, g % 7 as k from generate_series(1, 300000) g')[0].tag == 'SELECT 300000'
        for statement in ('analyze proto_stat', 'vacuum proto_stat', 'vacuum (analyze) proto_stat', 'analyze'):
            assert c.query("set statement_timeout='3ms'")[0].tag == 'SET'
            error = c.query(statement)[0].error
            assert error and error['C'] == '57014' and error['M'] == 'canceling statement due to statement timeout', (statement, error)
            assert c.query('reset statement_timeout')[0].tag == 'RESET'
        assert c.query("select count(*) from pg_stats where tablename='proto_stat'")[0].rows == [['0']]
        assert c.query("select analyze_count, vacuum_count from pg_stat_user_tables where relname='proto_stat'")[0].rows == [['0', '0']]
        c._send(b'Q', b'analyze proto_stat\0')
        time.sleep(0.002)
        cancel(c, c.backend_key)
        error = None
        while True:
            kind, body = c._read_message()
            if kind == 'E':
                error = pgclient._fields(body)
            if kind == 'Z':
                break
        # The ANALYZE may finish before the cancel arrives; either way the session stays usable.
        assert error is None or error['C'] == '57014', error
        assert c.query('select 44')[0].rows == [['44']]
        assert c.query('analyze proto_stat')[0].tag == 'ANALYZE'
        # Temporary-table statistics belong to the session: a second session numbers its
        # temporary relations the same way and must neither see nor disturb them.
        with pgclient.connect(*addr, timeout=30) as other:
            for session, rows in ((c, 40), (other, 7)):
                assert session.query('create temp table proto_tmp(a int)')[0].tag == 'CREATE TABLE'
                assert session.query('insert into proto_tmp select g from generate_series(1, %d) g' % rows)[0].tag == 'INSERT 0 %d' % rows
            assert c.query('analyze proto_tmp')[0].tag == 'ANALYZE'
            assert c.query("select count(*) from pg_stats where tablename='proto_tmp'")[0].rows == [['1']]
            assert other.query("select count(*) from pg_stats where tablename='proto_tmp'")[0].rows == [['0']]
            assert other.query("select reltuples from pg_class where relname='proto_tmp'")[0].rows == [['-1']]
            assert other.query('analyze proto_tmp')[0].tag == 'ANALYZE'
            assert other.query("select reltuples from pg_class where relname='proto_tmp'")[0].rows == [['7']]
            assert c.query("select reltuples from pg_class where relname='proto_tmp'")[0].rows == [['40']]
            assert c.query("select analyze_count from pg_stat_all_tables where relname='proto_tmp'")[0].rows == [['1']]
            assert other.query('drop table proto_tmp')[0].tag == 'DROP TABLE'
            assert c.query("select reltuples from pg_class where relname='proto_tmp'")[0].rows == [['40']]
            assert c.query('drop table proto_tmp')[0].tag == 'DROP TABLE'
            assert c.query("select count(*) from pg_stats where tablename='proto_tmp'")[0].rows == [['0']]
        print('ANALYZE/VACUUM timeout, cancel and per-session temporary statistics passed')
    finally:
        c.query('drop table if exists proto_stat')
        c.query('drop table proto_cancel')
