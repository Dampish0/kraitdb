//! `VACUUM` and `ANALYZE`: option rules, target expansion, permission
//! warnings, sampling and the durable statistics records (see statistics.rs).
//! VACUUM learns the free space of a table's pages and keeps the bookkeeping
//! PostgreSQL exposes (`last_vacuum`, `vacuum_count`, `reltuples`, ...);
//! VACUUM FULL has the store write the table and its indexes again.
use super::*;
use statistics::analyze::{self, Params};
use statistics::{ColumnStat, RelationStat, Slot};
use statistics_objects::StatisticsObject;
use sql::Maintain;
use std::sync::Arc;

/// Options after PostgreSQL's rules, whichever syntax spelled them.
#[derive(Default)]
struct Plan {
    vacuum: bool,
    analyze: bool,
    verbose: bool,
    full: bool,
    skip_locked: bool,
    /// INDEX_CLEANUP off: leave the indexes alone.
    keep_indexes: bool,
}

fn boolean(name: &str, value: &Option<String>, position: usize) -> Result<bool, SqlError> {
    match value.as_deref().map(|v| v.to_ascii_lowercase()).as_deref() {
        None | Some("true") | Some("on") | Some("1") => Ok(true),
        Some("false") | Some("off") | Some("0") => Ok(false),
        _ => { let _ = position; Err(SqlError::new("42601", format!("{} requires a Boolean value", name))) }
    }
}

fn plan(vacuum: bool, spec: &Maintain) -> Result<Plan, SqlError> {
    let mut workers: i64 = 0;
    let mut p = Plan { vacuum, analyze: !vacuum, ..Plan::default() };
    p.full = spec.full;
    p.verbose = spec.verbose;
    if vacuum && spec.analyze { p.analyze = true; }
    let what = if vacuum { "VACUUM" } else { "ANALYZE" };
    for o in &spec.options {
        let name = o.name.to_ascii_lowercase();
        let pos = o.position;
        let flag = |_: &str| boolean(&name, &o.value, o.position);
        match name.as_str() {
            "verbose" => p.verbose = flag("verbose")?,
            "skip_locked" => p.skip_locked = flag("skip_locked")?,
            "buffer_usage_limit" => {
                let v = o.value.clone().unwrap_or_default();
                let digits = v.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                let ok = v == "0" || digits.parse::<u64>().is_ok() && matches!(v[digits.len()..].to_ascii_lowercase().as_str(), "" | "kb" | "mb" | "gb" | "tb");
                if !ok {
                    let mut e = SqlError::at("22023", format!("BUFFER_USAGE_LIMIT option must be 0 or between 128 kB and 16777216 kB"), pos);
                    e.hint = Some(format!("Value: {}", v));
                    return Err(e);
                }
            }
            "analyze" | "analyse" if vacuum => p.analyze = flag("analyze")?,
            "full" if vacuum => p.full = flag("full")?,
            "freeze" | "disable_page_skipping" | "process_main" | "process_toast" | "truncate"
                | "skip_database_stats" | "only_database_stats" if vacuum => { flag("")?; }
            "index_cleanup" if vacuum => {
                let v = o.value.as_deref().map(|v| v.to_ascii_lowercase());
                if !matches!(v.as_deref(), None | Some("auto") | Some("true") | Some("on") | Some("1") | Some("false") | Some("off") | Some("0")) {
                    return Err(SqlError::new("42601", "index_cleanup requires a Boolean value".to_string()));
                }
                p.keep_indexes = matches!(v.as_deref(), Some("false") | Some("off") | Some("0"));
            }
            "parallel" if vacuum => {
                let v = o.value.clone().ok_or_else(|| SqlError::at("42601", "parallel option requires a value between 0 and 1024".to_string(), pos))?;
                let n: i64 = v.parse().map_err(|_| SqlError::new("42601", "parallel requires an integer value".to_string()))?;
                if !(0..=1024).contains(&n) {
                    return Err(SqlError::at("42601", format!("parallel workers for vacuum must be between 0 and 1024"), pos));
                }
                workers = n;
            }
            _ => return Err(SqlError::at("42601", format!("unrecognized {} option \"{}\"", what, name), pos)),
        }
    }
    // PostgreSQL checks the combination once every option is read, so order does not matter.
    if p.full && workers > 0 { return Err(SqlError::new("0A000", "VACUUM FULL cannot be performed in parallel".to_string())); }
    Ok(p)
}

/// Small deterministic generator for reservoir sampling.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        if n == 0 { 0 } else { self.0 % n }
    }
}

/// Stored values must round-trip through the heap codec by type OID.
fn representable(ty: Type) -> bool {
    match ty {
        Type::Named(_) | Type::Unknown => false,
        Type::Array(oid) => Type::scalar(oid).is_some(),
        _ => Type::scalar(ty.oid()).is_some(),
    }
}

fn normalize(mut slot: Slot) -> Slot {
    if !representable(slot.element) {
        slot.values = slot.values.map(|v| v.iter().map(|x| format_text(x).map_or(Value::Null, Value::Text)).collect());
        slot.element = Type::Text;
    }
    slot
}

/// Shrinks the variable parts of a record until it fits one catalog tuple.
fn fit(mut stat: ColumnStat) -> Result<Vec<u8>, SqlError> {
    loop {
        let bytes = stat.encode()?;
        if bytes.len() <= statistics::LIMIT { return Ok(bytes); }
        let mut shrunk = false;
        for slot in stat.slots.iter_mut() {
            let keep_extremes = slot.kind == 2;
            if let Some(values) = &mut slot.values {
                if values.len() > 2 {
                    let n = values.len();
                    if keep_extremes {
                        let target = (n + 1) / 2;
                        let thinned: Vec<Value> = (0..target).filter_map(|i| {
                            let pos = if target > 1 { i * (n - 1) / (target - 1) } else { 0 };
                            values.get(pos).cloned()
                        }).collect();
                        *values = thinned;
                    } else {
                        values.truncate(n - n / 4 - 1);
                        if let Some(numbers) = &mut slot.numbers {
                            let extra: Vec<f32> = numbers.iter().skip(n).copied().collect();
                            numbers.truncate(values.len());
                            numbers.extend(extra);
                        }
                    }
                    shrunk = true;
                }
            }
        }
        // The element-count histogram (kind 5) has numbers only: its last entry is
        // the average distinct-element count, the rest are percentile counts.
        for slot in stat.slots.iter_mut().filter(|s| s.kind == 5 && s.values.is_none()) {
            if let Some(numbers) = &mut slot.numbers {
                if numbers.len() > 3 {
                    let avg = numbers.pop();
                    let n = numbers.len();
                    let target = (n + 1) / 2;
                    let thinned: Vec<f32> = (0..target).filter_map(|i| {
                        let pos = if target > 1 { i * (n - 1) / (target - 1) } else { 0 };
                        numbers.get(pos).copied()
                    }).collect();
                    *numbers = thinned;
                    numbers.extend(avg);
                    shrunk = true;
                }
            }
        }
        if !shrunk { return Err(SqlError::new("54000", "statistics row too large".to_string())); }
    }
}

/// A table that ANALYZE or VACUUM was asked for.
pub struct Target {
    relid: u32,
    key: String,
    columns: Option<Vec<String>>,
}

impl Target {
    pub fn oid(&self) -> u32 { self.relid }

    /// Its rows are only in the session, so no other snapshot has them.
    pub fn temporary(&self) -> bool { counters::is_local(self.relid) }
}

/// What one pass over a table's rows found, still to be stored.
pub struct Sample {
    relid: u32,
    display: String,
    verbose: bool,
    analyze: bool,
    vacuum: bool,
    defs: Vec<(String, Type)>,
    total: usize,
    kept: usize,
    now: i64,
    columns: Vec<ColumnStat>,
    extended: Vec<StatisticsObject>,
}

impl Engine {
    /// Statistics of a temporary table live in the session, not in the shared catalog:
    /// every session numbers its temporary relations from the same OIDs.
    fn stats_of(&self, relid: u32) -> &statistics::Statistics {
        if counters::is_local(relid) { &self.temporary.stats } else { &self.objects.statistics }
    }

    fn stats_mut(&mut self, relid: u32) -> &mut statistics::Statistics {
        if counters::is_local(relid) { &mut self.temporary.stats } else { &mut self.objects.statistics }
    }

    fn stat_id(&mut self, relid: u32) -> Result<u32, SqlError> {
        if counters::is_local(relid) {
            self.temporary.stat_ids = self.temporary.stat_ids.saturating_add(1);
            return Ok(self.temporary.stat_ids);
        }
        self.tx_mut()?.catalog_oid()
    }

    fn stat_put(&mut self, relid: u32, id: u32, bytes: &[u8]) -> Result<(), SqlError> {
        if counters::is_local(relid) { return Ok(()); }
        self.tx_mut()?.catalog_put(id, bytes)
    }

    fn stat_delete(&mut self, relid: u32, id: u32) -> Result<(), SqlError> {
        if counters::is_local(relid) { return Ok(()); }
        self.tx_mut()?.catalog_delete(id)
    }

    fn default_target(&self) -> usize {
        self.settings.value("default_statistics_target").and_then(|v| v.parse().ok()).unwrap_or(100)
    }

    fn column_target(&self, relid: u32, column: &str) -> usize {
        match self.stats_of(relid).targets.get(&(relid, column.to_string())) {
            Some((_, n)) if *n >= 0 => usize::try_from(*n).unwrap_or(0),
            _ => self.default_target(),
        }
    }

    pub(super) fn maintenance(&mut self, vacuum: bool, spec: &Maintain) -> Result<QueryResult, SqlError> {
        let p = plan(vacuum, spec)?;
        let what = if vacuum { "VACUUM" } else { "ANALYZE" };
        if vacuum && (self.explicit || self.implicit_block) {
            return Err(SqlError::new("25001", "VACUUM cannot run inside a transaction block".to_string()));
        }
        if vacuum && !spec.targets.is_empty() && !p.analyze && spec.targets.iter().any(|t| !t.1.is_empty()) {
            return Err(SqlError::new("0A000", "ANALYZE option must be specified when a column list is provided".to_string()));
        }
        let (targets, mut result) = self.targets(vacuum, spec)?;
        for t in targets {
            self.check_cancel()?;
            let notices = self.maintain_table(&p, &t)?;
            result.notices.extend(notices);
        }
        self.dirty = true;
        self.invalidate();
        Ok(result)
    }

    /// The tables that `spec` names, or all that the user may maintain,
    /// with the warnings about those that are skipped.
    fn targets(&mut self, vacuum: bool, spec: &Maintain) -> Result<(Vec<Target>, QueryResult), SqlError> {
        let what = if vacuum { "VACUUM" } else { "ANALYZE" };
        let mut result = QueryResult::command(what.to_string());
        let mut targets = Vec::new();
        if spec.targets.is_empty() {
            let mut all: Vec<(u32, String)> = self.tables.values()
                .filter(|t| t.oid >= 16384 && t.view.as_ref().map_or(true, |v| v.materialized))
                .map(|t| (t.oid, t.key())).collect();
            all.sort();
            for (oid, key) in all {
                if !self.allowed(self.uid(), oid, "table", "maintain", "", false) { continue; }
                targets.push(Target { relid: oid, key, columns: None });
            }
        } else {
            for (name, columns) in &spec.targets {
                self.known_schema(name)?;
                let t = self.lookup(name).map_err(|mut e| { e.position = None; e })?;
                let shown = t.name.clone();
                if t.view.as_ref().map_or(false, |v| !v.materialized) || t.oid < 16384 {
                    if t.oid < 16384 && t.view.is_none() { continue; }
                    result = result.with_notice("WARNING", SqlError::new("01000",
                        format!("skipping \"{}\" --- cannot {} non-tables or special system tables", shown, what.to_lowercase())));
                    continue;
                }
                if !self.allowed(self.uid(), t.oid, "table", "maintain", "", false) {
                    result = result.with_notice("WARNING", SqlError::new("01000",
                        format!("permission denied to {} \"{}\", skipping it", what.to_lowercase(), shown)));
                    continue;
                }
                let mut names = Vec::new();
                for c in columns {
                    if t.column_index(&c.name).is_none() {
                        return Err(SqlError::new("42703", format!("column \"{}\" of relation \"{}\" does not exist", c.name, shown)));
                    }
                    names.push(c.name.clone());
                }
                targets.push(Target { relid: t.oid, key: t.key(), columns: if columns.is_empty() { None } else { Some(names) } });
            }
        }
        Ok((targets, result))
    }

    fn maintain_table(&mut self, p: &Plan, target: &Target) -> Result<Vec<Notice>, SqlError> {
        if p.vacuum && self.tables.get(&target.key).is_some() { self.reclaim(p, &target.key)?; }
        match self.sample_table(p, target, &|| Ok(()))? {
            Some(sample) => self.store_sample(sample, false),
            None => Ok(Vec::new()),
        }
    }

    /// Count the table's rows and, for ANALYZE, compute its statistics. Only
    /// reads, so it can run on a snapshot. `pause` is asked now and then
    /// whether to go on. None if the table is gone.
    fn sample_table(&mut self, p: &Plan, target: &Target, pause: &dyn Fn() -> Result<(), SqlError>)
        -> Result<Option<Sample>, SqlError> {
        let Some(table) = self.tables.get(&target.key).filter(|t| t.oid == target.relid) else { return Ok(None) };
        let relid = table.oid;
        let display = format!("{}.{}", self.space_name(table.schema), table.name);
        let defs: Vec<(String, Type)> = table.columns.iter().map(|c| (c.name.clone(), c.ty)).collect();
        let picked: Vec<usize> = match &target.columns {
            Some(names) => names.iter().filter_map(|n| defs.iter().position(|d| &d.0 == n)).collect(),
            None => (0..defs.len()).collect(),
        };
        let targets: Vec<usize> = picked.iter().map(|&i| defs.get(i).map_or(0, |d| self.column_target(relid, &d.0))).collect();
        let sample_cap = 300usize.saturating_mul(if p.analyze { targets.iter().copied().max().unwrap_or(0) } else { 0 });
        // One pass: count every row and keep a reservoir of the picked columns.
        let mut random = Random(0x9E37_79B9_7F4A_7C15 ^ u64::from(relid));
        let mut total = 0usize;
        let mut kept: Vec<(usize, Vec<Value>)> = Vec::new();
        {
            let tx = self.tx()?;
            tx.visit(relid, |_, row| {
                let n = total;
                total += 1;
                // Cancellation and statement_timeout, as in PostgreSQL's vacuum_delay_point.
                if n % 256 == 0 {
                    self.check_cancel()?;
                    pause()?;
                }
                if sample_cap == 0 { return Ok(true); }
                if kept.len() < sample_cap {
                    kept.push((n, picked.iter().map(|&i| row.get(i).cloned().unwrap_or(Value::Null)).collect()));
                } else {
                    let j = usize::try_from(random.below(n as u64 + 1)).unwrap_or(usize::MAX);
                    if let Some(slot) = kept.get_mut(j) {
                        *slot = (n, picked.iter().map(|&i| row.get(i).cloned().unwrap_or(Value::Null)).collect());
                    }
                }
                Ok(true)
            })?;
        }
        kept.sort_by_key(|k| k.0);
        let now = micros()?;
        let mut columns: Vec<ColumnStat> = Vec::new();
        if p.analyze && total > 0 {
            for (k, &i) in picked.iter().enumerate() {
                let Some((name, ty)) = defs.get(i) else { continue };
                let tgt = targets.get(k).copied().unwrap_or(0);
                if tgt == 0 { continue; }
                self.check_cancel()?;
                pause()?;
                let sample: Vec<Value> = kept.iter().map(|r| r.1.get(k).cloned().unwrap_or(Value::Null)).collect();
                let params = Params { ty: *ty, target: tgt, totalrows: total as f64,
                    eq: analyze::eq_operator(*ty), lt: analyze::lt_operator(*ty),
                    coll: if ty.is_text() { 100 } else { 0 } };
                let mut stat = analyze::column(&params, &sample)?;
                stat.relid = relid;
                stat.column = name.clone();
                stat.slots = stat.slots.into_iter().map(normalize).collect();
                columns.push(stat);
            }
        }
        let kept = kept.len();
        let extended = if p.analyze { self.maintaining(relid, |db| db.measure_extended(relid, pause))? } else { Vec::new() };
        Ok(Some(Sample { relid, display, verbose: p.verbose, analyze: p.analyze, vacuum: p.vacuum, defs, total, kept, now,
            columns, extended }))
    }

    /// Store what `sample_table` found, for the table as it is by now.
    fn store_sample(&mut self, sample: Sample, automatic: bool) -> Result<Vec<Notice>, SqlError> {
        let Sample { relid, display, verbose, analyze, vacuum, defs: sampled, total, kept, now, columns, extended } = sample;
        let mut notices = Vec::new();
        // Dropped meanwhile.
        let Some(table) = self.tables.of(relid) else { return Ok(notices) };
        let defs: Vec<(String, Type)> = table.columns.iter().map(|c| (c.name.clone(), c.ty)).collect();
        if verbose {
            if analyze { notices.push(Notice { severity: "INFO", error: SqlError::new("00000", format!("analyzing \"{}\"", display)) }); }
            if vacuum { notices.push(Notice { severity: "INFO", error: SqlError::new("00000", format!("vacuuming \"{}.{}\"", self.settings.database, display)) }); }
        }
        let mut width_sum = 0usize;
        if analyze && total > 0 {
            let mut written: Vec<ColumnStat> = Vec::new();
            for mut stat in columns {
                // A column that changed since it was read has no statistics.
                if !sampled.iter().any(|d| d.0 == stat.column && defs.contains(d)) { continue; }
                stat.id = match self.stats_of(relid).columns.get(&(relid, stat.column.clone(), false)) {
                    Some(old) => old.id,
                    None => self.stat_id(relid)?,
                };
                let bytes = fit(stat.clone())?;
                self.stat_put(relid, stat.id, &bytes)?;
                let stored = ColumnStat::decode(stat.id, &bytes)?;
                written.push(stored);
            }
            for s in &written { width_sum = width_sum.saturating_add(usize::try_from(s.width).unwrap_or(0)); }
            // Statistics of columns that no longer exist, or that are no longer analyzed.
            let stale: Vec<(String, u32)> = self.stats_of(relid).of(relid).iter()
                .filter(|s| !defs.iter().any(|d| d.0 == s.column))
                .map(|s| (s.column.clone(), s.id)).collect();
            for (column, id) in stale {
                self.stat_delete(relid, id)?;
                Arc::make_mut(&mut self.stats_mut(relid).columns).remove(&(relid, column, false));
            }
            for s in written {
                Arc::make_mut(&mut self.stats_mut(relid).columns).insert((relid, s.column.clone(), false), Arc::new(s));
            }
        }
        let old = self.stats_of(relid).relations.get(&relid).map(|r| (**r).clone());
        let mut rel = old.unwrap_or_default();
        if rel.id == 0 { rel.id = self.stat_id(relid)?; }
        rel.relid = relid;
        rel.reltuples = total as f32;
        let row_bytes = round8(23 + defs.len() / 8 + 1) + if analyze && width_sum > 0 { round8(width_sum) } else { round8(defs.len().saturating_mul(8)) } + 4;
        rel.relpages = if total == 0 { 0 } else { i32::try_from(total.saturating_mul(row_bytes) / 8168 + 1).unwrap_or(i32::MAX) };
        // PostgreSQL counts autovacuum's runs apart from the commands.
        if analyze && !automatic { rel.analyzed = now; rel.analyze_count = rel.analyze_count.saturating_add(1); }
        if vacuum { rel.vacuumed = now; rel.vacuum_count = rel.vacuum_count.saturating_add(1); }
        self.stat_put(relid, rel.id, &rel.encode())?;
        let live = i64::try_from(total).unwrap_or(i64::MAX);
        if analyze { self.counters.analyzed(relid, live, now, automatic); }
        if vacuum { self.counters.vacuumed(relid, live, now); }
        if verbose && analyze {
            notices.push(Notice { severity: "INFO", error: SqlError::new("00000", format!(
                "\"{}\": scanned {} of {} pages, containing {} live rows and 0 dead rows; {} rows in sample, {} estimated total rows",
                display.rsplit('.').next().unwrap_or(""), rel.relpages, rel.relpages, total, kept, total)) });
        }
        Arc::make_mut(&mut self.stats_mut(relid).relations).insert(relid, Arc::new(rel));
        for measured in extended { self.store_extended(measured)?; }
        Ok(notices)
    }

    /// The physical part of VACUUM; see docs/store.md "VACUUM".
    fn reclaim(&mut self, p: &Plan, key: &str) -> Result<(), SqlError> {
        let full = p.full;
        let Some(table) = self.tables.get(key) else { return Ok(()) };
        let relid = table.oid;
        let indexes: Vec<(u32, btree::Spec)> = table.indexes.iter().map(|x| (x.oid, x.spec.clone())).collect();
        // Rows move. Publishing this as a definition change makes a
        // transaction that keeps an older snapshot fail rather than write
        // at an old address.
        self.changed_catalog |= full;
        // Field by field, so the check can run while the transaction writes.
        let (settings, cancel) = (&self.settings, &self.cancel);
        let check = || {
            if settings.expired()? {
                return Err(SqlError::new("57014", "canceling statement due to statement timeout".to_string()));
            }
            params::check_cancel(cancel.as_deref())
        };
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        if full { return tx.rewrite_relation(relid, &indexes, check); }
        tx.survey_relation(relid, check)?;
        if !p.keep_indexes {
            for (index, _) in &indexes { tx.sweep_index(*index, check)?; }
        }
        Ok(())
    }

    pub(super) fn tx_mut(&mut self) -> Result<&mut Txn, SqlError> {
        self.batch.get_mut().as_mut().ok_or_else(no_transaction)
    }
}

impl Engine {
    /// `ALTER TABLE ... ALTER COLUMN ... SET STATISTICS n`; -1 restores the default.
    pub(super) fn set_statistics(&mut self, relid: u32, column: &str, n: i64) -> Result<QueryResult, SqlError> {
        let mut result = QueryResult::command("ALTER TABLE".to_string());
        if n < -1 {
            return Err(SqlError::new("22023", format!("statistics target {} is too low", n)));
        }
        let mut n = n;
        if n > 10000 {
            result = result.with_notice("WARNING", SqlError::new("22023", "lowering statistics target to 10000".to_string()));
            n = 10000;
        }
        let key = (relid, column.to_string());
        let old = self.stats_of(relid).targets.get(&key).map(|t| t.0);
        if n == -1 {
            if let Some(id) = old {
                self.stat_delete(relid, id)?;
                Arc::make_mut(&mut self.stats_mut(relid).targets).remove(&key);
            }
        } else {
            let id = match old { Some(id) => id, None => self.stat_id(relid)? };
            let bytes = statistics::encode_target(relid, column, n as i32)?;
            self.stat_put(relid, id, &bytes)?;
            Arc::make_mut(&mut self.stats_mut(relid).targets).insert(key, (id, n as i32));
        }
        self.dirty = true;
        self.invalidate();
        Ok(result)
    }

    /// DROP COLUMN and ALTER TYPE invalidate a column's statistics; RENAME keeps them.
    pub(super) fn column_changed(&mut self, relid: u32, column: &str, renamed: Option<&str>) -> Result<(), SqlError> {
        let mut ids = Vec::new();
        for inherited in [false, true] {
            let Some(s) = self.stats_of(relid).columns.get(&(relid, column.to_string(), inherited)).cloned() else { continue };
            Arc::make_mut(&mut self.stats_mut(relid).columns).remove(&(relid, column.to_string(), inherited));
            match renamed {
                Some(new) => {
                    let mut moved = (*s).clone();
                    moved.column = new.to_string();
                    let bytes = moved.encode()?;
                    self.stat_put(relid, moved.id, &bytes)?;
                    Arc::make_mut(&mut self.stats_mut(relid).columns).insert((relid, new.to_string(), inherited), Arc::new(moved));
                }
                None => ids.push(s.id),
            }
        }
        if let Some((id, n)) = self.stats_of(relid).targets.get(&(relid, column.to_string())).copied() {
            Arc::make_mut(&mut self.stats_mut(relid).targets).remove(&(relid, column.to_string()));
            match renamed {
                Some(new) => {
                    let bytes = statistics::encode_target(relid, new, n)?;
                    self.stat_put(relid, id, &bytes)?;
                    Arc::make_mut(&mut self.stats_mut(relid).targets).insert((relid, new.to_string()), (id, n));
                }
                None => ids.push(id),
            }
        }
        for id in ids { self.stat_delete(relid, id)?; }
        Ok(())
    }

    /// DROP TABLE removes every statistics record and counter of the relation and its indexes.
    pub(super) fn forget_statistics(&mut self, relid: u32, indexes: &[u32]) -> Result<(), SqlError> {
        for key in self.statistics_on(relid) { self.delete_statistics(&key)?; }
        for id in self.stats_of(relid).ids(relid) { self.stat_delete(relid, id)?; }
        self.stats_mut(relid).forget(relid);
        self.counters.forget(relid, indexes);
        Ok(())
    }
}

/// ANALYZE beside writers: the server reads each table from a snapshot, then
/// stores the result in a transaction of its own.
impl Engine {
    /// The tables of an ANALYZE command, and its result so far: the warnings
    /// about those that are skipped.
    pub fn analyze_targets(&mut self, spec: &Maintain) -> Result<(Vec<Target>, QueryResult), SqlError> {
        plan(false, spec)?;
        self.targets(false, spec)
    }

    /// Read one table for ANALYZE. It writes nothing.
    pub fn analyze_read(&mut self, spec: &Maintain, target: &Target, pause: &dyn Fn() -> Result<(), SqlError>)
        -> Result<Option<Sample>, SqlError> {
        let p = plan(false, spec)?;
        self.sample_table(&p, target, pause)
    }

    /// Store what `analyze_read` found. `automatic` counts it for autovacuum.
    pub fn analyze_write(&mut self, sample: Sample, automatic: bool) -> Result<Vec<Notice>, SqlError> {
        let notices = self.store_sample(sample, automatic)?;
        self.dirty = true;
        self.invalidate();
        Ok(notices)
    }

    /// The tables that automatic ANALYZE should read now: those with more
    /// than `threshold + scale * reltuples` changed rows since the last one,
    /// the table's storage parameters in place of these.
    pub fn analyze_due(&self, threshold: f64, scale: f64) -> Vec<Target> {
        let mut due: Vec<(u32, String)> = Vec::new();
        for t in self.tables.values() {
            if t.oid < 16384 || counters::is_local(t.oid) || t.part.key.is_some()
                || t.view.as_ref().map_or(false, |v| !v.materialized) { continue; }
            let option = |name: &str| t.settings.options.iter().find(|o| o.0 == name).map(|o| o.1.as_str());
            if option("autovacuum_enabled").map_or(false, |v| !parameters::enabled(v)) { continue; }
            let number = |name: &str, or: f64| option(name).and_then(|v| v.parse::<f64>().ok()).unwrap_or(or);
            let Some(count) = self.counters.table(t.oid) else { continue };
            let reltuples = self.objects.statistics.relations.get(&t.oid).map_or(0.0, |r| f64::from(r.reltuples).max(0.0));
            let limit = number("autovacuum_analyze_threshold", threshold)
                + number("autovacuum_analyze_scale_factor", scale) * reltuples;
            if count.modified as f64 > limit { due.push((t.oid, t.key())); }
        }
        due.sort();
        due.into_iter().map(|(relid, key)| Target { relid, key, columns: None }).collect()
    }
}

fn round8(n: usize) -> usize { n.saturating_add(7) / 8 * 8 }
