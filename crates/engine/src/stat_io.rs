//! `pg_stat_io`: PostgreSQL 17's rows. The storage layer keeps no I/O
//! counters, so what PostgreSQL counts is 0 here.
use super::*;
use Value::{Float8 as F, Int8 as L, Null as N};

/// A line per row: backend type, object, context, then a `.` or an `N` for
/// each counter column: `N` where PostgreSQL has NULL, as the backend never
/// does that operation.
const ROWS: &str = "autovacuum launcher|relation|bulkread|......NN....NN
autovacuum launcher|relation|normal|......NN...N..
autovacuum worker|relation|bulkread|......NN....NN
autovacuum worker|relation|normal|...........N..
autovacuum worker|relation|vacuum|............NN
background worker|relation|bulkread|......NN....NN
background worker|relation|bulkwrite|............NN
background worker|relation|normal|...........N..
background worker|relation|vacuum|............NN
background worker|temp relation|normal|....NN.....NNN
background writer|relation|normal|NN....NN.NNN..
checkpointer|relation|normal|NN....NN.NNN..
client backend|relation|bulkread|......NN....NN
client backend|relation|bulkwrite|............NN
client backend|relation|normal|...........N..
client backend|relation|vacuum|............NN
client backend|temp relation|normal|....NN.....NNN
slotsync worker|relation|bulkread|......NN....NN
slotsync worker|relation|bulkwrite|............NN
slotsync worker|relation|normal|...........N..
slotsync worker|relation|vacuum|............NN
slotsync worker|temp relation|normal|....NN.....NNN
standalone backend|relation|bulkread|......NN....NN
standalone backend|relation|bulkwrite|............NN
standalone backend|relation|normal|...........N..
standalone backend|relation|vacuum|............NN
startup|relation|bulkread|......NN....NN
startup|relation|bulkwrite|............NN
startup|relation|normal|...........N..
startup|relation|vacuum|............NN
walsender|relation|bulkread|......NN....NN
walsender|relation|bulkwrite|............NN
walsender|relation|normal|...........N..
walsender|relation|vacuum|............NN
walsender|temp relation|normal|....NN.....NNN";

const COUNTERS: [&str; 14] = ["reads", "read_time", "writes", "write_time", "writebacks", "writeback_time",
    "extends", "extend_time", "op_bytes", "hits", "evictions", "reuses", "fsyncs", "fsync_time"];

pub(super) fn rows(rows: &mut system::Rows) {
    for line in ROWS.lines() {
        let mut parts = line.split('|');
        let (Some(backend), Some(object), Some(context), Some(mask)) =
            (parts.next(), parts.next(), parts.next(), parts.next()) else { continue; };
        let mut fields = vec![("backend_type", system::text(backend)), ("object", system::text(object)),
            ("context", system::text(context)), ("stats_reset", N)];
        for (name, mark) in COUNTERS.into_iter().zip(mask.chars()) {
            let value = match name {
                _ if mark == 'N' => N,
                "op_bytes" => L(8192),
                _ if name.ends_with("_time") => F(0.0),
                _ => L(0),
            };
            fields.push((name, value));
        }
        rows.push(&fields);
    }
}
