//! pg_locks, replication and recovery state, statistics views and their counters.

use super::*;

/// One pg_locks row.
pub(crate) struct LockRow { pub(crate) database: u32, pub(crate) kind: &'static str, pub(crate) rel: Option<u32>, pub(crate) slot: Option<i32>, pub(crate) xid: Option<u64>, pub(crate) pid: u32, pub(crate) mode: u8, pub(crate) granted: bool,
    /// classid, objid and objsubid of an advisory lock.
    pub(crate) advisory: Option<(u32,u32,u8)> }

impl Engine {
    /// Sessions waiting in the row/table lock manager, with PostgreSQL's
    /// wait_event names, so pg_stat_activity can report lock waits.
    pub(crate) fn lock_waits(&self) -> Result<Vec<(u32,&'static str)>, SqlError> {
        let mut waits = Vec::new();
        for lock in self.pg_locks()? {
            if lock.granted { continue; }
            if !waits.iter().any(|(p,_)| *p == lock.pid) { waits.push((lock.pid,lock.kind)); }
        }
        Ok(waits)
    }

    /// The lock table as PostgreSQL shows it. A row lock lives in the
    /// tuple, not the lock table: a holder shows only its transaction ID.
    /// The first waiter for a row holds the heavyweight tuple lock and
    /// waits on a holder's ID (transactionid); later waiters queue on the
    /// tuple lock (tuple). A unique-key waiter waits on the inserter's ID.
    /// Lists every database's lock table (each database has its own).
    pub(crate) fn pg_locks(&self) -> Result<Vec<LockRow>, SqlError> {
        let mut out = Vec::new();
        for (database,manager) in self.lock_tables()? { Self::lock_rows(database,&manager,&mut out); }
        Ok(out)
    }

    fn lock_tables(&self) -> Result<Vec<(u32,std::sync::Arc<locks::Manager>)>, SqlError> {
        Ok(match &self.replication {
            Some(node) => node.sessions.lock_tables(),
            None => self.tx()?.locks.as_ref().map_or_else(Vec::new,|c| vec![(self.sec().database,c.manager.clone())]),
        })
    }

    /// The sessions that the one with this process ID waits for, and 0 for a
    /// prepared transaction.
    pub(crate) fn blocking_pids(&self, pid: i32) -> Result<Value, SqlError> {
        let mut out = Vec::new();
        if let Ok(pid) = u32::try_from(pid) {
            for (_,manager) in self.lock_tables()? {
                for by in manager.blocking(pid) {
                    out.push(Value::Int4(if locks::stands_in(by) { 0 } else { by as i32 }));
                }
            }
        }
        types::arrays::vector(Type::Int4,out)
    }

    pub(crate) fn lock_rows(database: u32, manager: &locks::Manager, out: &mut Vec<LockRow>) {
        use locks::Resource::*;
        let xids = manager.xids();
        let xid_of = |pid: u32| xids.iter().find(|(p,_)| *p == pid).map(|(_,x)| *x);
        for &(pid,xid) in &xids {
            out.push(LockRow { database, kind: "transactionid", rel: None, slot: None, xid: Some(xid), pid, mode: 6 /* ExclusiveLock */, granted: true, advisory: None });
        }
        let report = manager.report();
        let mut first: Vec<locks::Resource> = Vec::new();
        for (resource,pid,mode,granted) in &report {
            let (pid,mode,granted) = (*pid,*mode,*granted);
            match resource {
                Schema | Writers | Name(..) => {}
                Table(oid) => out.push(LockRow { database, kind: "relation", rel: Some(*oid), slot: None, xid: None, pid, mode, granted, advisory: None }),
                Row(oid,_,n) if !granted => {
                    let holder = report.iter().find(|(r,p,_,g)| r == resource && *g && *p != pid).map(|(_,p,_,_)| *p);
                    // Tuple lock strength: key share, share, no key update, update.
                    let tuple = match mode { locks::KEY_SHARE => 0, locks::SHARE => 1, locks::NO_KEY => 6, _ => 7 };
                    let slot = i32::try_from(*n).ok();
                    if holder.is_some() && !first.contains(resource) {
                        first.push(resource.clone());
                        out.push(LockRow { database, kind: "tuple", rel: Some(*oid), slot, xid: None, pid, mode: tuple, granted: true, advisory: None });
                        out.push(LockRow { database, kind: "transactionid", rel: None, slot: None, xid: holder.and_then(|h| xid_of(h)), pid, mode: locks::SHARE, granted: false, advisory: None });
                    } else {
                        out.push(LockRow { database, kind: "tuple", rel: Some(*oid), slot, xid: None, pid, mode: tuple, granted: false, advisory: None });
                    }
                }
                Key(..) if !granted => {
                    let holder = report.iter().find(|(r,p,_,g)| r == resource && *g && *p != pid).map(|(_,p,_,_)| *p);
                    out.push(LockRow { database, kind: "transactionid", rel: None, slot: None, xid: holder.and_then(|h| xid_of(h)), pid, mode: locks::SHARE, granted: false, advisory: None });
                }
                Row(..) | Key(..) => {}
                Advisory(class,object,sub) => out.push(LockRow { database, kind: "advisory", rel: None, slot: None, xid: None, pid, mode, granted, advisory: Some((*class,*object,*sub)) }),
            }
        }
        for pred in manager.ssi.report() {
            let slot = pred.slot.and_then(|n| i32::try_from(n).ok());
            let kind = if slot.is_some() { "tuple" } else { "relation" };
            out.push(LockRow { database, kind, rel: Some(pred.rel), slot, xid: None, pid: pred.pid, mode: locks::SI_READ, granted: true, advisory: None });
        }
    }

    pub(crate) fn statistics(&self, node: &repl::Node, rows: &mut Rows, name: &str, waits: &[(u32,&'static str)]) -> Result<(), SqlError> {
        let stamp = |n: u64| if n == 0 { N } else {
            types::Temporal::recv(types::TimeKind::Timestamptz, &n.to_be_bytes()).map(Value::Temporal).unwrap_or(N)
        };
        let all = self.sec().has(self.uid(), 3375, "usage");
        if name == "pg_stat_archiver" {
            let s = node.archiver_stats()?;
            rows.push(&[("archived_count",Value::Int8(s.archived)),("failed_count",Value::Int8(s.failed)),
                ("last_archived_wal",s.last.map_or(N,Value::Text)),("last_archived_time",stamp(s.time)),
                ("last_failed_wal",s.failure.map_or(N,Value::Text)),("last_failed_time",stamp(s.failed_at))]);
            return Ok(());
        }
        if name == "pg_stat_wal_receiver" {
            if let Some(r) = node.receiver()? {
                if !all { rows.push(&[("pid",I(2000000001))]); return Ok(()); }
                rows.push(&[("pid",I(2000000001)),("status",text("streaming")),
                    ("receive_start_lsn",Value::Text(repl::lsn(r.start))),("receive_start_tli",I(r.timeline as i32)),
                    ("written_lsn",Value::Text(repl::lsn(r.written))),("flushed_lsn",Value::Text(repl::lsn(r.flushed))),
                    ("received_tli",I(r.timeline as i32)),("last_msg_send_time",stamp(r.sent)),
                    ("last_msg_receipt_time",stamp(r.receipt)),("latest_end_lsn",Value::Text(repl::lsn(r.latest))),
                    ("slot_name",r.slot.map_or(N,Value::Text)),("sender_host",Value::Text(r.host)),("sender_port",I(r.port))]);
            }
            return Ok(());
        }
        let sessions = node.sessions.list();
        let senders = node.senders()?;
        for r in sessions {
            let visible = all || self.sec().has(self.uid(),r.role,"usage");
            let mut fields = vec![("pid",I(r.pid as i32)),("usesysid",id(r.role)),
                ("usename",text(self.sec().name(r.role))),("application_name",text(&r.application))];
            if !r.database.is_empty() {
                fields.push(("datid",id(r.datid)));
                fields.push(("datname",text(&r.database)));
            }
            if visible {
                fields.push(("client_addr",types::Inet::parse(types::NetKind::Inet,&r.addr).map(Value::Inet).unwrap_or(N)));
                fields.push(("client_port",I(i32::from(r.port))));
                fields.push(("backend_start",stamp(r.start)));
            }
            if name == "pg_stat_replication" {
                let Some(p) = senders.iter().find(|p| p.pid == r.pid) else { continue; };
                if visible {
                    fields.extend_from_slice(&[("state",text(&p.state)),("sync_state",text(&p.sync)),("sent_lsn",text(&p.sent)),
                        ("write_lsn",text(&p.write)),("flush_lsn",text(&p.flush)),("replay_lsn",text(&p.apply)),
                        ("reply_time",stamp(p.reply)),("sync_priority",I(if p.sync == "async" { 0 } else { 1 }))]);
                }
            } else if visible {
                fields.extend_from_slice(&[("state",text(&r.state)),("backend_type",text(&r.backend)),
                    ("xact_start",stamp(r.transaction)),("query_start",stamp(r.query_start)),("state_change",stamp(r.changed)),
                    ("query",text(&r.query)),("backend_xid",r.xid.map_or(N,|x| text(&x.to_string())))]);
                if let Some((kind, event)) = &r.wait {
                    fields.push(("wait_event_type",text(kind)));
                    fields.push(("wait_event",text(event)));
                } else if let Some((_, event)) = waits.iter().find(|(p,_)| *p == r.pid) {
                    fields.push(("wait_event_type",text("Lock")));
                    fields.push(("wait_event",text(event)));
                }
            } else {
                fields.push(("query",text("<insufficient privilege>")));
            }
            rows.push(&fields);
        }
        if name == "pg_stat_activity" {
            if node.receiver()?.is_some() { rows.push(&[("pid",I(2000000001)),("backend_type",text("walreceiver"))]); }
            if node.archiving()? { rows.push(&[("pid",I(2000000002)),("backend_type",text("archiver"))]); }
        }
        Ok(())
    }
}

/// `anyarray` text of a statistics slot, built like `array_out` over the element texts.
pub(crate) fn slot_text(values: &[Value]) -> Value {
    let items = values.iter().map(|v| format_text(v)).collect();
    types::arrays::strings(items).ok().and_then(|a| format_text(&a)).map_or(N,|s| Value::Text(s))
}

pub(crate) fn slot_numbers(numbers: &[f32]) -> Value {
    types::arrays::vector(Type::Float4,numbers.iter().map(|f| Value::Float4(*f)).collect()).unwrap_or(N)
}

impl Engine {
    /// `pg_statistic` and `pg_stats` rows from the durable ANALYZE records.
    pub(crate) fn statistic_rows(&self,rows: &mut Rows) -> Result<(),SqlError> {
        let stats = rows.table.name == "pg_stats";
        // The values are samples of other users' data: only superusers read the catalog itself.
        if !stats && !self.superuser() { return Err(roles::denied("permission denied for table pg_statistic".to_string())); }
        let all: Vec<(&(u32,String,bool),&std::sync::Arc<statistics::ColumnStat>)> = self.objects.statistics.columns.iter()
            .chain(self.temporary.stats.columns.iter()).collect();
        for ((relid,column,inherited),s) in all {
            let Some(t) = self.tables.of(*relid) else { continue };
            let Some(attnum) = t.column_index(column) else { continue };
            if stats {
                // PostgreSQL's view: SELECT on the column and no row security in force.
                let readable = self.allowed(self.uid(),t.oid,"table","select","",false)
                    || self.allowed(self.uid(),t.oid,"table","select",column,false);
                if !readable || self.protected_as(t,self.uid()) { continue; }
                let mut f: Vec<(&str,Value)> = vec![("schemaname",text(self.space_name(t.schema))),("tablename",text(&t.name)),
                    ("attname",text(column)),("inherited",B(*inherited)),("null_frac",Value::Float8(f64::from(s.nullfrac))),
                    ("avg_width",I(s.width)),("n_distinct",Value::Float8(f64::from(s.distinct)))];
                for slot in &s.slots {
                    let vals = slot.values.as_ref().map_or(N,|v| slot_text(v));
                    let nums = slot.numbers.as_ref().map_or(N,|v| slot_numbers(v));
                    match slot.kind {
                        1 => { f.push(("most_common_vals",vals)); f.push(("most_common_freqs",nums)); }
                        2 => f.push(("histogram_bounds",vals)),
                        3 => f.push(("correlation",slot.numbers.as_ref().and_then(|n| n.first()).map_or(N,|c| Value::Float8(f64::from(*c))))),
                        4 => {
                            f.push(("most_common_elems",vals));
                            f.push(("most_common_elem_freqs",nums));
                        }
                        5 => f.push(("elem_count_histogram",nums)),
                        _ => {}
                    }
                }
                rows.push(&f);
            } else {
                let mut f: Vec<(String,Value)> = vec![("starelid".to_string(),id(*relid)),("staattnum".to_string(),num(attnum.saturating_add(1))),
                    ("stainherit".to_string(),B(*inherited)),("stanullfrac".to_string(),Value::Float8(f64::from(s.nullfrac))),
                    ("stawidth".to_string(),I(s.width)),("stadistinct".to_string(),Value::Float8(f64::from(s.distinct)))];
                for n in 0..5usize {
                    let k = n + 1;
                    let slot = s.slots.get(n);
                    f.push((format!("stakind{}",k),Value::Int2(slot.map_or(0,|s| s.kind))));
                    f.push((format!("staop{}",k),id(slot.map_or(0,|s| s.op))));
                    f.push((format!("stacoll{}",k),id(slot.map_or(0,|s| s.coll))));
                    f.push((format!("stanumbers{}",k),slot.and_then(|s| s.numbers.as_ref()).map_or(N,|v| slot_numbers(v))));
                    f.push((format!("stavalues{}",k),slot.and_then(|s| s.values.as_ref()).map_or(N,|v| slot_text(v))));
                }
                let borrowed: Vec<(&str,Value)> = f.iter().map(|(k,v)| (k.as_str(),v.clone())).collect();
                rows.push(&borrowed);
            }
        }
        Ok(())
    }
}

pub(crate) fn stamp(n: i64) -> Value {
    if n == 0 { return N; }
    types::Temporal::recv(types::TimeKind::Timestamptz, &n.to_be_bytes()).map(Value::Temporal).unwrap_or(N)
}

impl Engine {
    /// Whether a relation belongs in the `user` (rather than `sys`) flavour of a statistics view.
    pub(crate) fn stat_scope(&self,schema: u32,name: &str) -> bool {
        let system = matches!(self.space_name(schema),"pg_catalog"|"information_schema") || self.space_name(schema).starts_with("pg_toast");
        match name {
            n if n.contains("_user_") => !system,
            n if n.contains("_sys_") => system,
            _ => true,
        }
    }

    /// Rows of `pg_stat_statements` and `pg_stat_statements_info`.
    pub(crate) fn statement_rows(&self,rows: &mut Rows) {
        let (entries,dealloc,reset) = self.counters.statements.snapshot();
        if rows.table.name == "pg_stat_statements_info" {
            rows.push(&[("dealloc",Value::Int8(dealloc)),("stats_reset",stamp(if reset == 0 { self.started } else { reset }))]);
            return;
        }
        let me = self.uid();
        let see = self.superuser();
        for ((queryid,user,database),e) in entries {
            let shown = see || user == me;
            let f = Value::Float8;
            let big = Value::Int8;
            let zero = || Value::Numeric(types::Decimal { mantissa: 0, scale: 0 });
            let sd = if e.calls > 0 { (e.m2.max(0.0) / e.calls as f64).sqrt() } else { 0.0 };
            rows.push(&[("userid",id(user)),("dbid",id(database)),("toplevel",B(true)),
                ("queryid",if shown { big(queryid) } else { N }),
                ("query",text(if shown { &e.text } else { "<insufficient privilege>" })),
                ("plans",big(0)),("total_plan_time",f(0.0)),("min_plan_time",f(0.0)),("max_plan_time",f(0.0)),("mean_plan_time",f(0.0)),("stddev_plan_time",f(0.0)),
                ("calls",big(e.calls)),("total_exec_time",f(e.total)),("min_exec_time",f(e.min)),("max_exec_time",f(e.max)),
                ("mean_exec_time",f(e.mean)),("stddev_exec_time",f(sd)),("rows",big(e.rows)),
                ("shared_blks_hit",big(0)),("shared_blks_read",big(0)),("shared_blks_dirtied",big(0)),("shared_blks_written",big(0)),
                ("local_blks_hit",big(0)),("local_blks_read",big(0)),("local_blks_dirtied",big(0)),("local_blks_written",big(0)),
                ("temp_blks_read",big(0)),("temp_blks_written",big(0)),
                ("shared_blk_read_time",f(0.0)),("shared_blk_write_time",f(0.0)),("local_blk_read_time",f(0.0)),("local_blk_write_time",f(0.0)),
                ("temp_blk_read_time",f(0.0)),("temp_blk_write_time",f(0.0)),
                ("wal_records",big(0)),("wal_fpi",big(0)),("wal_bytes",zero()),
                ("jit_functions",big(0)),("jit_generation_time",f(0.0)),("jit_inlining_count",big(0)),("jit_inlining_time",f(0.0)),
                ("jit_optimization_count",big(0)),("jit_optimization_time",f(0.0)),("jit_emission_count",big(0)),("jit_emission_time",f(0.0)),
                ("jit_deform_count",big(0)),("jit_deform_time",f(0.0)),
                ("stats_since",stamp(e.since)),("minmax_stats_since",stamp(e.minmax_since))]);
        }
    }

    /// One row of `pg_stat_*_tables` or `pg_statio_*_tables` from the in-memory counters.
    pub(crate) fn stat_table_row(&self,rows: &mut Rows,t: &Table) {
        let view = rows.table.name.clone();
        if !self.stat_scope(t.schema,&view) { return; }
        let c = self.counters.table(t.oid).unwrap_or_default();
        let big = |n: i64| Value::Int8(n);
        if view.contains("statio") {
            let indexed = !t.indexes.is_empty();
            rows.push(&[("relid",id(t.oid)),("schemaname",text(self.space_name(t.schema))),("relname",text(&t.name)),
                ("heap_blks_read",big(0)),("heap_blks_hit",big(0)),
                ("idx_blks_read",if indexed { big(0) } else { N }),("idx_blks_hit",if indexed { big(0) } else { N })]);
            return;
        }
        let has = !t.indexes.is_empty();
        rows.push(&[("relid",id(t.oid)),("schemaname",text(self.space_name(t.schema))),("relname",text(&t.name)),
            ("seq_scan",big(c.seq_scan)),("last_seq_scan",stamp(c.last_seq)),("seq_tup_read",big(c.seq_tup_read)),
            ("idx_scan",if has { big(c.idx_scan) } else { N }),("last_idx_scan",if has { stamp(c.last_idx) } else { N }),
            ("idx_tup_fetch",if has { big(c.idx_tup_fetch) } else { N }),
            ("n_tup_ins",big(c.ins)),("n_tup_upd",big(c.upd)),("n_tup_del",big(c.del)),("n_tup_hot_upd",big(c.hot)),
            ("n_tup_newpage_upd",big(c.newpage)),("n_live_tup",big(c.live)),("n_dead_tup",big(c.dead)),
            ("n_mod_since_analyze",big(c.modified)),("n_ins_since_vacuum",big(c.ins_since_vacuum)),
            ("last_vacuum",stamp(c.last_vacuum)),("last_autovacuum",N),("last_analyze",stamp(c.last_analyze)),("last_autoanalyze",stamp(c.last_autoanalyze)),
            ("vacuum_count",big(c.vacuum_count)),("autovacuum_count",big(0)),("analyze_count",big(c.analyze_count)),("autoanalyze_count",big(c.autoanalyze_count))]);
    }

    /// One row of `pg_stat_*_indexes` or `pg_statio_*_indexes`.
    pub(crate) fn stat_index_row(&self,rows: &mut Rows,t: &Table,x: &Index) {
        let view = rows.table.name.clone();
        if !self.stat_scope(t.schema,&view) { return; }
        let c = self.counters.index(x.oid).unwrap_or_default();
        let big = |n: i64| Value::Int8(n);
        if view.contains("statio") {
            rows.push(&[("relid",id(t.oid)),("indexrelid",id(x.oid)),("schemaname",text(self.space_name(t.schema))),
                ("relname",text(&t.name)),("indexrelname",text(&x.spec.name)),("idx_blks_read",big(0)),("idx_blks_hit",big(0))]);
            return;
        }
        rows.push(&[("relid",id(t.oid)),("indexrelid",id(x.oid)),("schemaname",text(self.space_name(t.schema))),
            ("relname",text(&t.name)),("indexrelname",text(&x.spec.name)),("idx_scan",big(c.scans)),("last_idx_scan",stamp(c.last)),
            ("idx_tup_read",big(c.tup_read)),("idx_tup_fetch",big(c.tup_fetch))]);
    }

    /// `pg_stat_get_*` for one table or index OID. An unknown OID counts as zero, as in PostgreSQL.
    pub(crate) fn stat_value(&self,name: &str,oid: u32) -> Value {
        let table = self.counters.table(oid);
        let index = self.counters.index(oid);
        let is_index = index.is_some() || self.tables.values().any(|t| t.indexes.iter().any(|x| x.oid == oid));
        let t = table.unwrap_or_default();
        let i = index.unwrap_or_default();
        let big = |n: i64| Value::Int8(n);
        match name {
            "pg_stat_get_numscans" => big(if is_index { i.scans } else { t.seq_scan }),
            "pg_stat_get_tuples_returned" => big(if is_index { i.tup_read } else { t.seq_tup_read }),
            "pg_stat_get_tuples_fetched" => big(if is_index { i.tup_fetch } else { t.idx_tup_fetch }),
            "pg_stat_get_lastscan" => stamp(if is_index { i.last } else { t.last_seq.max(t.last_idx) }),
            "pg_stat_get_tuples_inserted" => big(t.ins),
            "pg_stat_get_tuples_updated" => big(t.upd),
            "pg_stat_get_tuples_deleted" => big(t.del),
            "pg_stat_get_tuples_hot_updated" => big(t.hot),
            "pg_stat_get_tuples_newpage_updated" => big(t.newpage),
            "pg_stat_get_live_tuples" => big(t.live),
            "pg_stat_get_dead_tuples" => big(t.dead),
            "pg_stat_get_mod_since_analyze" => big(t.modified),
            "pg_stat_get_ins_since_vacuum" => big(t.ins_since_vacuum),
            "pg_stat_get_vacuum_count" => big(t.vacuum_count),
            "pg_stat_get_analyze_count" => big(t.analyze_count),
            "pg_stat_get_autovacuum_count" => big(0),
            "pg_stat_get_autoanalyze_count" => big(t.autoanalyze_count),
            "pg_stat_get_last_vacuum_time" => stamp(t.last_vacuum),
            "pg_stat_get_last_analyze_time" => stamp(t.last_analyze),
            "pg_stat_get_last_autovacuum_time" => N,
            "pg_stat_get_last_autoanalyze_time" => stamp(t.last_autoanalyze),
            _ => N,
        }
    }

    /// `pg_stat_reset()` and friends; they need superuser, as PostgreSQL's default privileges do.
    pub(crate) fn stat_reset(&self,name: &str,oid: u32) -> Result<Value,SqlError> {
        if matches!(name,"pg_stat_reset"|"pg_stat_reset_single_table_counters"|"pg_stat_reset_shared") && !self.superuser() {
            return Err(SqlError::new("42501",format!("permission denied for function {}",name)));
        }
        match name {
            "pg_stat_reset" => self.counters.reset(),
            "pg_stat_reset_single_table_counters" => self.counters.reset_one(oid),
            "pg_stat_force_next_flush" => self.counters.force_next_flush(),
            _ => {}
        }
        Ok(Value::Text(String::new()))
    }
}
