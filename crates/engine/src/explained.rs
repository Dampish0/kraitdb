//! `EXPLAIN` as a statement: the plan of what it explains, the run that
//! ANALYZE asks for, and the result in the format the options name. How each
//! kind of plan prints itself is next to the plan; [`tree`] makes the
//! structured formats of the same lines.
use super::*;
use sql::{Explain, InsertSource, PlanFormat, Select};
use std::time::{Duration, Instant};
mod tree;

/// The statement whose effects count: under ANALYZE it is the explained one.
pub(super) fn acting(statement: &Statement) -> &Statement {
    match statement {
        Statement::Explain(e) if e.analyze => match &e.statement {
            Statement::DeclareCursor(d) => &d.query,
            s => s,
        },
        s => s,
    }
}

pub(super) fn columns(format: PlanFormat) -> Vec<Column> {
    let type_oid = match format {
        PlanFormat::Text | PlanFormat::Yaml => Type::Text.oid(),
        PlanFormat::Json => Type::Json.oid(),
        PlanFormat::Xml => 142,
    };
    vec![Column { name: "QUERY PLAN".to_string(), type_oid, type_size: -1, type_modifier: -1, table_oid: 0, column_number: 0 }]
}

/// What a run under ANALYZE measured. Only the whole statement is.
struct Run {
    rows: usize,
    time: Duration,
}

fn milliseconds(d: Duration) -> String { format!("{:.3}", d.as_secs_f64() * 1000.0) }

/// Puts the plan `inner` under the node that ends `lines`.
fn nest(lines: &mut Vec<String>, inner: Vec<String>) {
    for (n, line) in inner.into_iter().enumerate() {
        lines.push(if n == 0 { format!("  ->  {}", line) } else { format!("      {}", line) });
    }
}

/// A `VALUES` list of several rows that is the whole query.
fn listed(s: &Select) -> bool {
    s.set.as_ref().map_or(false, |c| c.rows.is_some()) && s.order_by.is_empty() && s.limit.is_none() && s.offset.is_none()
}

const VALUES: &str = "Values Scan on \"*VALUES*\"";

impl Engine {
    pub(super) fn explain(&mut self, e: &Explain) -> Result<QueryResult, SqlError> {
        let started = Instant::now();
        let blank = e.generic && self.params.is_none();
        if blank { self.params = Some(params::Parameters::new(Vec::new(), Vec::new())); }
        let lines = self.analyze(&e.statement).and_then(|_| self.plan_lines(&e.statement));
        if blank { self.params = None; }
        let mut lines = lines?;
        let planning = started.elapsed();
        let mut notices = Vec::new();
        let mut run = None;
        if e.analyze {
            if matches!(e.statement, Statement::TableAs(..) | Statement::View(_)) {
                return Err(SqlError::new("0A000", "EXPLAIN ANALYZE of a statement that creates a table is not supported".to_string()));
            }
            let started = Instant::now();
            if let Ok(mut tallies) = self.tallies.try_borrow_mut() { *tallies = Some(Default::default()); }
            let result = self.run_statement(acting(&e.statement));
            let time = started.elapsed();
            // The same plan again, now with what its arms returned.
            let again = match (&result,&e.statement) {
                (Ok(_),Statement::Select(_)) => Some(self.plan_lines(&e.statement)),
                _ => None,
            };
            if let Ok(mut tallies) = self.tallies.try_borrow_mut() { *tallies = None; }
            let result = result?;
            if let Some(again) = again { lines = again?; }
            run = Some(Run { rows: result.rows.len(), time });
            notices = result.notices;
        }
        let mut result = QueryResult::command("EXPLAIN".to_string());
        result.columns = Some(columns(e.format));
        result.rows = match e.format {
            PlanFormat::Text => text(e, lines, planning, run),
            _ => vec![tree::print(e.format, structured(e, &lines, planning, run))],
        }.into_iter().map(|line| vec![Some(line)]).collect();
        result.notices = notices;
        Ok(result)
    }

    fn plan_lines(&self, statement: &Statement) -> Result<Vec<String>, SqlError> {
        let mut lines = Vec::new();
        match statement {
            Statement::Select(s) => self.query_lines(&mut lines, s)?,
            Statement::TableAs(_, _, _, s, _) => self.query_lines(&mut lines, s)?,
            Statement::View(v) => self.query_lines(&mut lines, &v.query)?,
            Statement::DeclareCursor(d) => match d.query.as_ref() {
                Statement::Select(s) => self.query_lines(&mut lines, s)?,
                _ => return Err(unsupported()),
            },
            Statement::Insert(s) => self.explain_insert(&mut lines, s)?,
            Statement::Update(s) => self.explain_target(&mut lines, "Update", &s.table, s.filter.as_ref(),
                s.assignments.iter().any(|a| !matches!(a.value.kind,ExprKind::Column { .. })))?,
            Statement::Delete(s) => self.explain_target(&mut lines, "Delete", &s.table, s.filter.as_ref(), false)?,
            Statement::Merge(s) => self.explain_merge(&mut lines, s)?,
            _ => return Err(unsupported()),
        }
        Ok(lines)
    }

    fn query_lines(&self, lines: &mut Vec<String>, s: &Select) -> Result<(), SqlError> {
        let plan = self.plan(s, None, None)?;
        if listed(s) { lines.push(VALUES.to_string()); return Ok(()); }
        plan.explain(self, lines)
    }

    fn explain_insert(&self, lines: &mut Vec<String>, s: &sql::Insert) -> Result<(), SqlError> {
        let table = self.lookup(&s.table)?;
        let known = s.alias.as_ref().filter(|a| **a != table.name);
        lines.push(match known {
            Some(a) => format!("Insert on {} {}", table.name, a),
            None => format!("Insert on {}", table.name),
        });
        if let Some(c) = self.bind_conflict(s)? {
            lines.push(format!("  Conflict Resolution: {}", if c.assignments.is_empty() { "NOTHING" } else { "UPDATE" }));
            let arbiters = c.arbiters();
            if !arbiters.is_empty() { lines.push(format!("  Conflict Arbiter Indexes: {}", arbiters.join(", "))); }
            if let Some(filter) = &c.filter {
                // The filter reads the row in the way and then EXCLUDED.
                let mut both = table.clone();
                let name = known.map_or(table.name.as_str(), |a| a.as_str());
                for column in &mut both.columns { column.name = format!("{}.{}", name, column.name); }
                for column in &table.columns {
                    let mut column = column.clone();
                    column.name = format!("excluded.{}", column.name);
                    both.columns.push(column);
                }
                lines.push(format!("  Conflict Filter: {}", explain::expression(self, &both, filter, sql::MAX_HEIGHT)));
            }
        }
        let mut inner = Vec::new();
        match &s.source {
            InsertSource::Values(rows) if rows.len() > 1 => inner.push(VALUES.to_string()),
            InsertSource::Values(_) | InsertSource::DefaultValues => inner.push("Result".to_string()),
            InsertSource::Select(q) => self.query_lines(&mut inner, q)?,
        }
        nest(lines, inner);
        Ok(())
    }
}

fn unsupported() -> SqlError { SqlError::new("0A000", "unsupported EXPLAIN statement".to_string()) }

fn text(e: &Explain, mut lines: Vec<String>, planning: Duration, run: Option<Run>) -> Vec<String> {
    if let (Some(run), Some(top)) = (&run, lines.first_mut()) {
        let time = milliseconds(run.time);
        top.push_str(&if e.timing { format!(" (actual time={}..{} rows={} loops=1)", time, time, run.rows) }
            else { format!(" (actual rows={} loops=1)", run.rows) });
    }
    if e.summary {
        lines.push(format!("Planning Time: {} ms", milliseconds(planning)));
        if let Some(run) = &run { lines.push(format!("Execution Time: {} ms", milliseconds(run.time))); }
    }
    lines
}

/// The same facts as fields. The result is complete when its first row is
/// sent, so both times of the top node are the same.
fn structured(e: &Explain, lines: &[String], planning: Duration, run: Option<Run>) -> tree::Fields {
    let mut actual = Vec::new();
    if let Some(run) = &run {
        if e.timing {
            actual.push(tree::raw("Actual Startup Time", milliseconds(run.time)));
            actual.push(tree::raw("Actual Total Time", milliseconds(run.time)));
        }
        actual.push(tree::raw("Actual Rows", run.rows.to_string()));
        actual.push(tree::raw("Actual Loops", "1".to_string()));
    }
    let mut fields = vec![tree::plan(lines, actual)];
    if e.summary { fields.push(tree::raw("Planning Time", milliseconds(planning))); }
    if let Some(run) = &run {
        fields.push(tree::triggers());
        if e.summary { fields.push(tree::raw("Execution Time", milliseconds(run.time))); }
    }
    fields
}
