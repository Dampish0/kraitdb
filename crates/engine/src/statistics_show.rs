//! What ANALYZE counts for extended statistics (the number of distinct values
//! of every set of items), and what `pg_statistic_ext`, `pg_statistic_ext_data`,
//! `pg_stats_ext` and the `pg_get_statisticsobjdef` functions show of them.
use super::*;
use functions_user::invalid;
use statistics_objects::{all_kinds, text_array, Item, StatisticsObject, MOST_ITEMS};

/// The rows that ANALYZE looks at, at most.
const SAMPLE: usize = 30_000;

/// Every set of two or more of `n` items, smaller sets first, as bit masks.
fn combinations(n: usize) -> Vec<u8> {
    let mut all = Vec::new();
    for size in 2..=n.min(MOST_ITEMS) {
        // Ordered by their members: {0,1} {0,2} {1,2}.
        let mut masks: Vec<(Vec<u32>, u8)> = (0..=u8::MAX).filter_map(|mask| {
            let members: Vec<u32> = (0..8).filter(|i| mask >> i & 1 == 1).collect();
            (members.len() == size && members.iter().all(|&i| (i as usize) < n)).then_some((members, mask))
        }).collect();
        masks.sort();
        all.extend(masks.into_iter().map(|m| m.1));
    }
    all
}

impl Engine {
    /// Count the distinct values of every set of items, for the objects that
    /// ask for it, from one sample of the table. `store_extended` saves them.
    pub(super) fn measure_extended(&mut self, table: u32, pause: &dyn Fn() -> Result<(), SqlError>)
        -> Result<Vec<StatisticsObject>, SqlError> {
        let mut measured = Vec::new();
        for key in self.statistics_on(table) {
            let Some(mut s) = self.objects.extended.get(&key).cloned() else { continue; };
            let Some(t) = self.tables.of(table).cloned() else { break; };
            if s.target == 0 { continue; }
            let mut bound = Vec::new();
            for item in &s.items {
                bound.push(match item {
                    Item::Column(name) => {
                        let n = t.required_column(name)?;
                        Bound::new(Kind::Column(n), t.columns.get(n).ok_or_else(invalid)?.ty, 0)
                    }
                    Item::Expression(source) => self.settled(&t, &policies::stored_expression(source)?,
                        "statistics expressions")?.1,
                });
            }
            let mut rows = Vec::new();
            let mut total = 0u64;
            let mut state = 0x9E37_79B9_7F4A_7C15u64 ^ u64::from(table);
            self.tx()?.visit(table, |_, row| {
                total = total.saturating_add(1);
                if total % 256 == 0 {
                    self.check_cancel()?;
                    pause()?;
                }
                if rows.len() < SAMPLE {
                    rows.push(row.to_vec());
                } else {
                    state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
                    let j = usize::try_from((state >> 32).checked_rem(total).unwrap_or(0)).unwrap_or(usize::MAX);
                    if let Some(slot) = rows.get_mut(j) { *slot = row.to_vec(); }
                }
                Ok(true)
            })?;
            if total == 0 { continue; }
            let mut values = Vec::with_capacity(rows.len());
            for row in &rows {
                let execution = Execution::new(self);
                let mut texts = Vec::new();
                for b in &bound {
                    let v = eval(&execution, b, row, &[])?;
                    texts.push(format!("{:?}", v));
                }
                values.push(texts);
            }
            let mut counts = Vec::new();
            for mask in combinations(s.items.len()) {
                self.check_cancel()?;
                let mut keys: Vec<String> = values.iter().map(|row| row.iter().enumerate()
                    .filter(|(i, _)| u32::try_from(*i).ok().and_then(|i| mask.checked_shr(i)).map_or(false, |m| m & 1 == 1))
                    .map(|(_, v)| v.as_str()).collect::<Vec<_>>().join("\0")).collect();
                keys.sort_unstable();
                let (mut distinct, mut once) = (0u64, 0u64);
                for same in keys.chunk_by(|a, b| a == b) {
                    distinct = distinct.saturating_add(1);
                    if same.len() == 1 { once = once.saturating_add(1); }
                }
                // PostgreSQL's estimate (Haas and Stokes) from a sample.
                let (n, d, f1, all) = (rows.len() as f64, distinct as f64, once as f64, total as f64);
                let estimate = n * d / (n - f1 + f1 * n / all);
                counts.push((mask, estimate.clamp(d, all).round_ties_even() as u64));
            }
            s.distinct = Some(counts);
            measured.push(s);
        }
        Ok(measured)
    }

    /// Save the counts, unless the object was dropped meanwhile.
    pub(super) fn store_extended(&mut self, measured: StatisticsObject) -> Result<(), SqlError> {
        let key = namespace::key(measured.schema, &measured.name);
        let Some(mut now) = self.objects.extended.get(&key).filter(|s| s.oid == measured.oid).cloned() else { return Ok(()) };
        now.distinct = measured.distinct;
        self.save_statistics(now)
    }

    /// `pg_get_statisticsobjdef`, `_columns` and `_expressions`.
    pub(super) fn statistics_text(&self, function: &str, oid: u32) -> Value {
        let Some(s) = self.objects.extended.values().find(|s| s.oid == oid) else { return Value::Null; };
        match function {
            "pg_get_statisticsobjdef_columns" => Value::Text(s.definition(self)),
            "pg_get_statisticsobjdef_expressions" => {
                let all: Vec<String> = s.expressions().into_iter().map(|e| self.statistics_shown(e)).collect();
                if all.is_empty() { Value::Null } else { text_array(&all, Type::Text) }
            }
            _ => {
                let asked: Vec<&str> = all_kinds().into_iter().filter(|k| s.kinds & k.0 != 0).map(|k| k.1).collect();
                let kinds = if asked.is_empty() || asked.len() == all_kinds().len() { String::new() }
                    else { format!(" ({})", asked.join(", ")) };
                Value::Text(format!("CREATE STATISTICS {}{} ON {} FROM {}", self.statistics_label(s), kinds,
                    s.definition(self), self.reg_name(2205, s.table)))
            }
        }
    }

    pub(super) fn statistics_visible(&self, oid: u32) -> Value {
        let Some(s) = self.objects.extended.values().find(|s| s.oid == oid) else { return Value::Null; };
        let first = self.path_ids(true).into_iter()
            .find(|id| self.objects.extended.contains_key(&namespace::key(*id, &s.name)));
        Value::Bool(first == Some(s.schema))
    }

    pub(super) fn statistic_ext_rows(&self, name: &str, rows: &mut system::Rows) {
        let mut all: Vec<_> = self.objects.extended.values().collect();
        all.sort_by_key(|s| s.oid);
        for s in all {
            let Some(table) = self.tables.of(s.table) else { continue; };
            let numbers = s.numbers(table);
            let keys = numbers.iter().filter(|n| **n > 0).map(i64::to_string).collect::<Vec<_>>().join(" ");
            let letters: Vec<String> = s.letters().into_iter().map(str::to_string).collect();
            let expressions: Vec<String> = s.expressions().into_iter().map(|e| self.statistics_shown(e)).collect();
            let ndistinct = s.ndistinct(table).map_or(Value::Null, Value::Text);
            match name {
                "pg_statistic_ext" => rows.push(&[("oid", system::id(s.oid)), ("stxrelid", system::id(s.table)),
                    ("stxname", system::text(&s.name)), ("stxnamespace", system::id(s.schema)),
                    ("stxowner", system::id(s.owner)), ("stxkeys", system::vector(Type::Int2, &keys)),
                    ("stxstattarget", if s.target < 0 { Value::Null } else { Value::Int4(s.target) }),
                    ("stxkind", text_array(&letters, Type::Text)),
                    ("stxexprs", if expressions.is_empty() { Value::Null }
                        else { Value::Text(expressions.join(", ")) })]),
                _ if s.distinct.is_none() => {}
                "pg_statistic_ext_data" => rows.push(&[("stxoid", system::id(s.oid)),
                    ("stxdinherit", Value::Bool(table.part.key.is_some())), ("stxdndistinct", ndistinct)]),
                _ => {
                    let columns: Vec<String> = s.columns().into_iter().map(str::to_string).collect();
                    rows.push(&[("schemaname", system::text(self.space_name(table.schema))),
                        ("tablename", system::text(&table.name)),
                        ("statistics_schemaname", system::text(self.space_name(s.schema))),
                        ("statistics_name", system::text(&s.name)),
                        ("statistics_owner", system::text(self.sec().name(s.owner))),
                        ("attnames", if columns.is_empty() { Value::Null } else { text_array(&columns, Type::Text) }),
                        ("exprs", if expressions.is_empty() { Value::Null }
                            else { text_array(&expressions, Type::Text) }),
                        ("kinds", text_array(&letters, Type::Text)),
                        ("inherited", Value::Bool(table.part.key.is_some())), ("n_distinct", ndistinct)]);
                }
            }
        }
    }
}
