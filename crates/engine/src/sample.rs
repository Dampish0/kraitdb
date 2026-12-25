//! `TABLESAMPLE`: a table scan that keeps a part of the rows. Whether a row
//! is kept depends on the seed and on where the row is, so the same seed
//! gives the same rows while the table doesn't change. `BERNOULLI` decides
//! for each row and `SYSTEM` for each page.
use super::*;

/// A sampled table of a FROM clause.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sample {
    pub table: u32,
    /// The principal whose policies hold, and what of the system columns the
    /// rows carry, as for any table scan.
    pub who: u32,
    pub system: u8,
    pub only: bool,
    by_page: bool,
    percent: Bound,
    seed: Option<Bound>,
    /// Told apart from the other samples of a statement that have no seed.
    place: u64,
    /// The arguments as EXPLAIN shows them, where they are literals.
    shown: (Option<String>, Option<String>),
}

/// A literal argument as PostgreSQL shows it once it has its type.
fn literal(e: &sql::Expr, ty: &str) -> Option<String> {
    let (ExprKind::Number(text) | ExprKind::String(text)) = &e.kind else { return None; };
    let value = text.trim().parse::<f64>().ok()?;
    Some(format!("'{}'::{}", value, ty))
}

/// The choice of one scan of a sample: its percentage and seed.
pub(super) struct Drawn {
    percent: f64,
    seed: u64,
    by_page: bool,
}

impl Drawn {
    /// Whether the row at `slot` of this page of the table `part` is in it.
    pub(super) fn keeps(&self, part: u32, page: u32, slot: u64) -> bool {
        let hash = mix(mix(self.seed, u64::from(part)), u64::from(page));
        chosen(if self.by_page { hash } else { mix(hash, slot) }, self.percent)
    }
}

fn parameter_error(message: &str) -> SqlError { SqlError::new("2202H", message.to_string()) }

/// Mix a value into a hash (the finalizer of SplitMix64).
fn mix(hash: u64, value: u64) -> u64 {
    let mut x = hash.wrapping_add(value).wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Whether the row or page with this hash is in a sample of `percent`.
fn chosen(hash: u64, percent: f64) -> bool {
    percent >= 100.0 || ((hash >> 11) as f64) < percent / 100.0 * 9_007_199_254_740_992.0
}

impl Engine {
    /// Bind the clause of `r`, which reads the table `t`. Its arguments see
    /// the queries around this one, not the tables beside it.
    pub(super) fn bind_sample(&self, hidden: &join::Scope, r: &sql::TableRef, t: &Table, clause: &sql::Sample,
        who: u32, system: u8) -> Result<Sample, SqlError> {
        let method = &clause.method;
        let found = method.schema.as_deref().map_or(true, |s| s == "pg_catalog")
            && matches!(method.name.as_str(), "bernoulli" | "system");
        if !found {
            return Err(SqlError::at("42704", format!("tablesample method {} does not exist",
                namespace::display_name(method)), method.position));
        }
        let [argument] = clause.args.as_slice() else {
            return Err(SqlError::at("2202H", format!("tablesample method {} requires 1 argument, not {}",
                method.name, clause.args.len()), method.position));
        };
        let mut binder = Binder::query(self, hidden.outer.as_deref(), "functions in FROM");
        let value = binder.bind(argument)?;
        let percent = binder.coerce_implicit(value, Type::Float4)?;
        let seed = match &clause.repeatable {
            Some(e) => {
                let value = binder.bind(e)?;
                Some(binder.coerce_implicit(value, Type::Float8)?)
            }
            None => None,
        };
        Ok(Sample { table: t.oid, who, system, only: r.only, by_page: method.name == "system", percent, seed,
            place: u64::try_from(r.name.position).unwrap_or(0),
            shown: (literal(argument, "real"),
                clause.repeatable.as_ref().and_then(|e| literal(e, "double precision"))) })
    }

    /// Evaluate the arguments of the clause for one scan.
    pub(super) fn draw_sample(&self, exec: &Execution, sample: &Sample, outer: &[Value]) -> Result<Drawn, SqlError> {
        let percent = match eval(exec, &sample.percent, outer, &[])? {
            Value::Float4(p) => f64::from(p),
            _ => return Err(parameter_error("TABLESAMPLE parameter cannot be null")),
        };
        let seed = match &sample.seed {
            Some(b) => match eval(exec, b, outer, &[])? {
                Value::Float8(s) => mix(0, s.to_bits()),
                _ => return Err(SqlError::new("2202G", "TABLESAMPLE REPEATABLE parameter cannot be null".to_string())),
            },
            // Another for each statement, the same when it's scanned again.
            None => mix(mix(0, u64::try_from(self.stmt_start).unwrap_or(0)), sample.place),
        };
        if !(percent >= 0.0 && percent <= 100.0) {
            return Err(parameter_error("sample percentage must be between 0 and 100"));
        }
        Ok(Drawn { percent, seed, by_page: sample.by_page })
    }

    pub(super) fn sample_rows(&self, exec: &Execution, sample: &Sample, outer: &[Value]) -> Result<Vec<Row>, SqlError> {
        let drawn = self.draw_sample(exec, sample, outer)?;
        let table = self.input_table(sample.table)?;
        let mut rows = Vec::new();
        if table.oid < 16384 {
            for (at, mut row) in self.system_rows(table)?.into_iter().enumerate() {
                if !drawn.keeps(table.oid, 0, u64::try_from(at).unwrap_or(0)) { continue; }
                if sample.system != 0 { system_columns::computed(table, std::slice::from_mut(&mut row)); }
                rows.push(row);
            }
            return Ok(rows);
        }
        let filter = self.row_filter_as(table, "select", false, sample.who)?;
        for part in self.members(table, sample.only) {
            let stored = part.scan(&self.tx()?, self.cancel.as_deref())?;
            for (tid, mut row) in stored {
                self.check_cancel()?;
                if !drawn.keeps(part.table.oid, tid.0, u64::from(tid.1)) { continue; }
                if let Some(f) = &filter { if !f.passes(self, &row)? { continue; } }
                system_columns::extend(&self.tx()?, part.table, sample.system, tid, &mut row)?;
                exec.charge(&row)?;
                rows.push(row);
            }
        }
        Ok(rows)
    }

    /// `Sample Scan on t`, for each table that has rows of it.
    pub(super) fn explain_sample(&self, lines: &mut Vec<String>, depth: usize, sample: &Sample, alias: &str)
        -> Result<(), SqlError> {
        let table = self.input_table(sample.table)?;
        let parts: Vec<&Table> = self.members(table, sample.only).into_iter().map(|m| m.table).collect();
        let many = parts.len() > 1;
        if many { explain::node(lines, depth, "Append"); }
        let depth = if many { depth.saturating_add(6) } else { depth };
        for (n, part) in parts.iter().enumerate() {
            let name = if part.oid == table.oid && !many {
                if alias == table.name { table.name.clone() } else { format!("{} {}", table.name, alias) }
            } else if many { format!("{} {}_{}", part.name, alias, n.saturating_add(1)) }
            else { format!("{} {}", part.name, alias) };
            explain::node(lines, depth, &format!("Sample Scan on {}", name));
            let method = if sample.by_page { "system" } else { "bernoulli" };
            let show = |shown: &Option<String>, b: &Bound| shown.clone()
                .unwrap_or_else(|| explain::expression(self, part, b, sql::MAX_HEIGHT));
            let mut line = format!("{}  Sampling: {} ({})", " ".repeat(depth), method,
                show(&sample.shown.0, &sample.percent));
            if let Some(seed) = &sample.seed {
                line.push_str(&format!(" REPEATABLE ({})", show(&sample.shown.1, seed)));
            }
            lines.push(line);
        }
        Ok(())
    }
}
