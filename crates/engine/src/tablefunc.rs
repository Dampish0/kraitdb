//! The tablefunc extension: `normal_rand`, `crosstab` and `connectby`, and the
//! row types of `crosstab2` to `crosstab4`. The queries given as arguments run
//! as the caller, in the caller's transaction, and may only read.
use super::*;
use sql::Statement;
use std::collections::BTreeMap;
use types::Type::{self, Float8, Int4, Text};

pub(crate) const NAME: &str = "tablefunc";

/// The OIDs of the functions, in the order of `routines`, then the row types.
pub(crate) const FIRST_OID: u32 = 16220;
const FIRST_TYPE: u32 = 16231;
/// Every OID that an object of this extension can have.
pub(crate) const OIDS: std::ops::Range<u32> = 16220..16280;

/// How the binder spells a call whose rows fill columns of a FROM item, and one
/// in a select list, whose rows are single composite values.
const FROM: &str = "#tf:";
const LIST: &str = "#tflist:";

/// The server's own bound on how deep `connectby` follows a chain.
const MAX_DEPTH: i32 = 5_000;

/// What a function gives.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Gives {
    Numbers,
    Record,
    /// `tablefunc_crosstab_N`.
    Row(u32),
}

pub(crate) struct Routine {
    pub name: &'static str,
    pub args: &'static [Type],
    pub gives: Gives,
    /// pg_proc's `prosrc`.
    pub source: &'static str,
}

macro_rules! r {
    ($name:expr, $args:expr, $gives:expr, $source:expr) => {
        Routine { name: $name, args: $args, gives: $gives, source: $source }
    };
}

/// Built per use, as `extensions::routines` is. The place of a function gives
/// its OID, so new ones go at the end.
pub(crate) fn routines() -> [Routine; 11] {[
    r!("normal_rand", &[Int4, Float8, Float8], Gives::Numbers, "normal_rand"),
    r!("crosstab", &[Text], Gives::Record, "crosstab"),
    r!("crosstab2", &[Text], Gives::Row(2), "crosstab"),
    r!("crosstab3", &[Text], Gives::Row(3), "crosstab"),
    r!("crosstab4", &[Text], Gives::Row(4), "crosstab"),
    r!("crosstab", &[Text, Int4], Gives::Record, "crosstab"),
    r!("crosstab", &[Text, Text], Gives::Record, "crosstab_hash"),
    r!("connectby", &[Text, Text, Text, Text, Int4, Text], Gives::Record, "connectby_text"),
    r!("connectby", &[Text, Text, Text, Text, Int4], Gives::Record, "connectby_text"),
    r!("connectby", &[Text, Text, Text, Text, Text, Int4, Text], Gives::Record, "connectby_text_serial"),
    r!("connectby", &[Text, Text, Text, Text, Text, Int4], Gives::Record, "connectby_text_serial"),
]}

pub(crate) fn is_name(name: &str) -> bool { routines().iter().any(|f| f.name == name) }

/// The OID of the row type of `crosstabN`.
fn row_type(n: u32) -> u32 { FIRST_TYPE.saturating_add(n.saturating_sub(2)) }

/// Whether `ty`, or the type of its elements, is one of the row types.
pub(crate) fn provides(ty: Type) -> bool {
    let oid = ty.element().unwrap_or(ty).oid();
    oid >= FIRST_TYPE && oid <= row_type(4)
}

/// Whether the type with this OID is a member of the extension.
pub(crate) fn member_type(oid: u32) -> bool { oid >= FIRST_TYPE && oid <= row_type(4) }

fn category_fields(n: u32) -> Vec<(String, Type)> {
    std::iter::once("row_name".to_string()).chain((1..=n).map(|i| format!("category_{}", i)))
        .map(|name| (name, Text)).collect()
}

/// The row types exist only while the extension is installed. Nothing is stored
/// for them: they are made again whenever the catalog is read.
pub(crate) fn register(types: &mut BTreeMap<u32, named::Named>, schema: u32) {
    for n in 2..=4 {
        let fields = category_fields(n);
        let domains = vec![0; fields.len()];
        let modifiers = vec![None; fields.len()];
        types.insert(row_type(n), named::Named { schema, name: format!("tablefunc_crosstab_{}", n),
            history: Vec::new(), kind: named::Data::Composite(fields), domains, modifiers });
    }
}

pub(crate) fn unregister(types: &mut BTreeMap<u32, named::Named>) {
    for n in 2..=4 { types.remove(&row_type(n)); }
}

/// The function that a call with these arguments means, by the rules of
/// `extensions::call`.
pub(crate) fn find(name: &str, args: &[Bound]) -> Option<Routine> {
    let mut best: Option<(u32, Routine)> = None;
    for f in routines().into_iter().filter(|f| f.name == name && f.args.len() == args.len()) {
        let score = args.iter().zip(f.args).try_fold(0u32, |sum, (a, &t)| {
            let points = if a.ty == t { 3 }
                else if a.ty == Type::Unknown { if t == Text { 2 } else { 1 } }
                else if bind::implicit_cast(a.ty, t) { 1 }
                else { return None };
            Some(sum.saturating_add(points))
        });
        if let Some(score) = score {
            if best.as_ref().map_or(true, |b| score > b.0) { best = Some((score, f)); }
        }
    }
    best.map(|b| b.1)
}

fn coerced(b: &mut Binder, f: &Routine, args: Vec<Bound>) -> Result<Vec<Bound>, SqlError> {
    args.into_iter().zip(f.args).map(|(a, &t)| b.coerce_implicit(a, t)).collect()
}

fn made(name: String, args: Vec<Bound>, record: Vec<rows::Field>, pos: usize) -> srf::Function {
    srf::Function { pos, name, args, user: None, record, table: None }
}

fn field(name: &str, ty: Type) -> rows::Field { rows::Field { name: name.to_string(), ty, modifier: None, domain: 0 } }

/// A call as a FROM item: its columns are those of its row type, those that the
/// column definition list names, or the one column of `normal_rand`.
pub(crate) fn from_item(db: &Engine, b: &mut Binder, f: Routine, values: Vec<Bound>,
    definitions: &[(sql::Ident, sql::TypeName)], alias: &str, pos: usize)
    -> Result<(srf::Function, Vec<join::Slot>), SqlError> {
    let args = coerced(b, &f, values)?;
    let record = match f.gives {
        Gives::Record => {
            if definitions.is_empty() {
                return Err(SqlError::at("42601",
                    "a column definition list is required for functions returning \"record\"".to_string(), pos));
            }
            db.definition_fields(definitions)?
        }
        other => {
            if let Some((first, _)) = definitions.first() {
                let message = if other == Gives::Numbers { "a column definition list is only allowed for functions returning \"record\"" }
                    else { "a column definition list is redundant for a function returning a named composite type" };
                return Err(SqlError::at("42601", message.to_string(), first.position));
            }
            match other {
                Gives::Row(n) => category_fields(n).iter().map(|(name, ty)| field(name, *ty)).collect(),
                _ => vec![field(alias, Float8)],
            }
        }
    };
    let columns = crate::record_call::slots(&record, alias);
    Ok((made(format!("{}{}", FROM, f.name), args, record, pos), columns))
}

/// A call in a select list, with the type of its values.
pub(crate) fn in_list(b: &mut Binder, f: Routine, values: Vec<Bound>, pos: usize)
    -> Result<(srf::Function, Type), SqlError> {
    let args = coerced(b, &f, values)?;
    match f.gives {
        Gives::Numbers => Ok((made(format!("{}{}", FROM, f.name), args, Vec::new(), pos), Float8)),
        Gives::Row(n) => {
            let record = category_fields(n).iter().map(|(name, ty)| field(name, *ty)).collect();
            Ok((made(format!("{}{}", LIST, f.name), args, record, pos), Type::Named(row_type(n))))
        }
        Gives::Record => {
            let message = if f.name == "connectby" { "materialize mode required, but it is not allowed in this context" }
                else { "function returning record called in context that cannot accept type record" };
            Err(SqlError::new("0A000", message.to_string()))
        }
    }
}

/// The row type of a FROM item that stands for a whole row, if it has one.
pub(crate) fn row_kind(name: &str) -> Option<join::RowKind> {
    let name = name.strip_prefix(FROM)?;
    let gives = routines().into_iter().find(|f| f.name == name)?.gives;
    Some(match gives {
        Gives::Numbers => join::RowKind::Scalar,
        Gives::Record => join::RowKind::Record,
        Gives::Row(n) => join::RowKind::Table(row_type(n)),
    })
}

/// Whether the call runs statements of its own.
pub(crate) fn runs_queries(name: &str) -> bool {
    name.strip_prefix(FROM).or_else(|| name.strip_prefix(LIST)).is_some_and(|n| n != "normal_rand")
}

pub(crate) fn is_call(name: &str) -> bool { name.starts_with(FROM) || name.starts_with(LIST) }

/// The rows of a call whose arguments are not NULL.
pub(crate) fn rows(db: &Engine, call: &srf::Function, args: &[Value]) -> Result<Vec<Row>, SqlError> {
    let (name, list) = match call.name.strip_prefix(LIST) {
        Some(name) => (name, true),
        None => (call.name.strip_prefix(FROM).ok_or_else(scalar::bad)?, false),
    };
    // The caller counts the rows that it keeps.
    let mark = db.memory.mark();
    let out = match (name, args) {
        ("normal_rand", [Value::Int4(n), mean, deviation]) => random_rows(db, *n, mean, deviation),
        ("connectby", _) => connectby(db, &call.record, args),
        ("crosstab", [Value::Text(source), Value::Text(categories)]) =>
            db.crosstab_hashed(&call.record, source, categories),
        (_, [Value::Text(source)]) | (_, [Value::Text(source), Value::Int4(_)]) => db.crosstab_plain(&call.record, source),
        _ => Err(scalar::bad()),
    };
    db.memory.release(mark);
    let out = out?;
    if !list { return Ok(out); }
    let names: types::FieldNames = Some(call.record.iter().map(|f| f.name.clone()).collect::<Vec<_>>().into());
    let id = routines().into_iter().find(|f| f.name == name)
        .and_then(|f| match f.gives { Gives::Row(n) => Some(row_type(n)), _ => None }).ok_or_else(scalar::bad)?;
    Ok(out.into_iter().map(|row| vec![Value::Record(id, call.record.iter().map(|f| f.ty).zip(row).collect(), names.clone())]).collect())
}

fn keep(db: &Engine, out: &mut Vec<Row>, row: Row) -> Result<(), SqlError> {
    db.memory.add(crate::memory::row_bytes(&row))?;
    out.push(row);
    Ok(())
}

fn random_rows(db: &Engine, n: i32, mean: &Value, deviation: &Value) -> Result<Vec<Row>, SqlError> {
    if n < 0 { return Err(SqlError::new("22023", "number of rows cannot be negative".to_string())); }
    let args = [mean.clone(), deviation.clone()];
    let mut out = Vec::new();
    for _ in 0..n {
        db.check_cancel()?;
        let value = db.random_function("random_normal", &args)?;
        keep(db, &mut out, vec![value])?;
    }
    Ok(out)
}

/// A column of the result of a query given as an argument.
#[derive(Clone)]
struct Column {
    ty: Type,
    typmod: i32,
}

#[derive(Default)]
struct Answer {
    columns: Vec<Column>,
    rows: Vec<Row>,
}

/// The words that PostgreSQL names a statement by, as far as its text, from
/// its first word on, shows them.
fn tag(text: &str) -> String {
    let mut words = text.split(|c: char| !c.is_ascii_alphabetic() && c != '_').filter(|w| !w.is_empty())
        .map(str::to_ascii_uppercase)
        .filter(|w| !matches!(w.as_str(),
            "OR" | "REPLACE" | "UNIQUE" | "TEMP" | "TEMPORARY" | "UNLOGGED" | "GLOBAL" | "LOCAL" | "TRUSTED"));
    let first = words.next().unwrap_or_default();
    match first.as_str() {
        "CREATE" | "DROP" | "ALTER" | "REFRESH" => {
            let second = words.next().unwrap_or_default();
            if second == "MATERIALIZED" { format!("{} MATERIALIZED VIEW", first) }
            else { format!("{} {}", first, second) }
        }
        "TRUNCATE" => "TRUNCATE TABLE".to_string(),
        _ => first,
    }
}

fn read_only(text: &str, what: String) -> SqlError {
    let mut e = SqlError::new("0A000", format!("{} is not allowed in a non-volatile function", what));
    e.context = Some(format!("SQL statement \"{}\"", text));
    e
}

impl Engine {
    /// Runs a query that an argument holds, in a frame of its own as a routine
    /// has, and gives the result of its last statement.
    fn argument_query(&self, text: &str) -> Result<Answer, SqlError> {
        let _memory = crate::memory::scope(&self.memory);
        let marker = 0u8;
        let stack = self.stack.enter(&marker)?;
        self.check_cancel()?;
        let mut child = self.callee(stack);
        child.reading.nested = true;
        let mut slot = self.batch.try_borrow_mut().map_err(|_| no_transaction())?;
        *child.batch.get_mut() = slot.take();
        let result = child.refresh().and_then(|_| child.read_statements(text));
        *slot = child.batch.get_mut().take();
        if result.is_ok() {
            child.settings.settle();
            self.settings.adopt(&child.settings, &[], false);
            self.take_back(&child);
        }
        result
    }

    fn read_statements(&mut self, text: &str) -> Result<Answer, SqlError> {
        let mut answer = Answer::default();
        // A position in this text would be taken for one in the outer statement.
        let inner = |mut e: SqlError| { e.position = None; e };
        for (start, statement) in sql::parse_located(text).map_err(inner)? {
            // PostgreSQL gives no rows for transaction commands.
            if procedures::control(&statement).is_some() { answer = Answer::default(); continue; }
            let Statement::Select(select) = &statement else {
                // A `WITH` is named after the statement it ends in.
                let name = match &statement {
                    Statement::With(_, last) if matches!(**last, Statement::Select(_)) => "SELECT".to_string(),
                    _ => tag(text.get(start..).unwrap_or(text)),
                };
                return Err(read_only(text, name));
            };
            if !select.locks.is_empty() { return Err(read_only(text, "SELECT FOR UPDATE".to_string())); }
            if select.ctes.iter().any(|c| c.change.is_some()) { return Err(read_only(text, "SELECT".to_string())); }
            let plan = self.plan(select, None, None).map_err(inner)?;
            let columns = plan.targets.iter().map(|t| Column { ty: t.bound.ty, typmod: t.bound.typmod }).collect();
            let rows = self.select_advanced(&plan).map_err(inner)?;
            answer = Answer { columns, rows };
        }
        Ok(answer)
    }

    /// The text that a type's output function gives.
    fn shown(&self, v: &Value) -> Option<String> {
        if v.is_null() { None } else { self.settings.format(v) }
    }

    fn column_type_name(&self, ty: Type, typmod: i32) -> String {
        match typmod {
            m if m >= 0 => crate::system::type_label(self, ty.oid(), m).unwrap_or_else(|| self.type_name(ty)),
            _ => self.type_name(ty),
        }
    }

    /// Whether a column of the query can stand for `want` as it is, and the
    /// two names if it cannot.
    fn unlike(&self, have: &Column, want: &rows::Field) -> Option<(String, String)> {
        let typmod = want.modifier.and_then(|n| i32::try_from(n).ok()).and_then(|n| n.checked_add(4)).unwrap_or(-1);
        if want.domain == 0 && have.ty == want.ty && (typmod < 0 || typmod == have.typmod) { return None; }
        let wanted = if want.domain != 0 { self.type_name(Type::Named(want.domain)) }
            else { self.column_type_name(want.ty, typmod) };
        Some((self.column_type_name(have.ty, have.typmod), wanted))
    }

    /// The value of a column, read from its text by the input of the type that
    /// the caller asks for.
    fn read_as(&self, text: Option<String>, want: &rows::Field) -> Result<Value, SqlError> {
        let value = match text {
            Some(text) => plpgsql::Spi::coerce(self, &Value::Text(text), Text, want.ty, want.modifier)?,
            None => Value::Null,
        };
        self.check_typed(want.domain, want.ty, &value)?;
        Ok(value)
    }

    /// `crosstab(text)`: consecutive rows of one name fill one row, in the
    /// order that they come.
    fn crosstab_plain(&self, record: &[rows::Field], source: &str) -> Result<Vec<Row>, SqlError> {
        let answer = self.argument_query(source)?;
        let mut out = Vec::new();
        if answer.rows.is_empty() { return Ok(out); }
        let [name, _, value] = answer.columns.as_slice() else {
            return Err(SqlError::new("22023", "invalid crosstab source data query".to_string())
                .with_detail("The query must return 3 columns: row_name, category, and value.".to_string()));
        };
        let wrong = |detail: String| SqlError::new("42804", "invalid crosstab return type".to_string()).with_detail(detail);
        let Some((first, values)) = record.split_first().filter(|r| !r.1.is_empty()) else {
            return Err(wrong("Return row must have at least two columns.".to_string()));
        };
        if let Some((have, want)) = self.unlike(name, first) {
            return Err(wrong(format!("Source row_name datatype {} does not match return row_name datatype {}.", have, want)));
        }
        for (i, field) in values.iter().enumerate() {
            if let Some((have, want)) = self.unlike(value, field) {
                return Err(wrong(format!("Source value datatype {} does not match return value datatype {} in column {}.",
                    have, want, i.saturating_add(2))));
            }
        }
        let names: Vec<Option<String>> = answer.rows.iter().map(|r| r.first().and_then(|v| self.shown(v))).collect();
        let mut at = 0;
        while at < names.len() {
            self.check_cancel()?;
            let group = names.get(at).ok_or_else(scalar::bad)?;
            let mut row = vec![self.read_as(group.clone(), first)?];
            let mut filled = values.iter();
            while names.get(at) == Some(group) {
                if let Some(field) = filled.next() {
                    let text = answer.rows.get(at).and_then(|r| r.get(2)).and_then(|v| self.shown(v));
                    row.push(self.read_as(text, field)?);
                }
                at = at.saturating_add(1);
            }
            for field in filled { row.push(self.read_as(None, field)?); }
            keep(self, &mut out, row)?;
        }
        Ok(out)
    }

    /// The names of the categories, each with its place.
    fn categories(&self, text: &str) -> Result<BTreeMap<String, usize>, SqlError> {
        let answer = self.argument_query(text)?;
        let mut found = BTreeMap::new();
        if answer.rows.is_empty() { return Ok(found); }
        if answer.columns.len() != 1 {
            return Err(SqlError::new("22023", "invalid crosstab categories query".to_string())
                .with_detail("The query must return one column.".to_string()));
        }
        for row in &answer.rows {
            let Some(name) = row.first().and_then(|v| self.shown(v)) else {
                return Err(SqlError::new("22004", "crosstab category value must not be null".to_string()));
            };
            let place = found.len();
            if found.insert(name, place).is_some() {
                return Err(SqlError::new("42710", "duplicate category name".to_string()));
            }
        }
        Ok(found)
    }

    /// `crosstab(text, text)`: the second query names the categories, and a
    /// value goes to the column of its category.
    fn crosstab_hashed(&self, record: &[rows::Field], source: &str, categories: &str) -> Result<Vec<Row>, SqlError> {
        let wrong = |detail: String| SqlError::new("42804", "invalid crosstab return type".to_string()).with_detail(detail);
        if record.len() < 2 { return Err(wrong("Return row must have at least two columns.".to_string())); }
        let categories = self.categories(categories)?;
        let answer = self.argument_query(source)?;
        let mut out = Vec::new();
        if answer.rows.is_empty() { return Ok(out); }
        let width = answer.columns.len();
        if width < 3 {
            return Err(SqlError::new("22023", "invalid crosstab source data query".to_string())
                .with_detail("The query must return at least 3 columns: row_name, category, and value.".to_string()));
        }
        if categories.is_empty() {
            return Err(SqlError::new("21000", "crosstab categories query must return at least one row".to_string()));
        }
        // The name and the other columns of the query, then one per category.
        let plain = width.saturating_sub(2);
        let columns = plain.saturating_add(categories.len());
        if record.len() != columns {
            return Err(wrong(format!("Return row must have {} columns, not {}.", columns, record.len())));
        }
        let names: Vec<Option<String>> = answer.rows.iter().map(|r| r.first().and_then(|v| self.shown(v))).collect();
        let mut at = 0;
        while at < names.len() {
            self.check_cancel()?;
            let group = names.get(at).ok_or_else(scalar::bad)?;
            let mut texts: Vec<Option<String>> = vec![None; columns];
            let first = answer.rows.get(at).ok_or_else(scalar::bad)?;
            for (to, from) in texts.iter_mut().zip(first.iter().take(plain)) { *to = self.shown(from); }
            while names.get(at) == Some(group) {
                let row = answer.rows.get(at).ok_or_else(scalar::bad)?;
                let category = row.get(plain).and_then(|v| self.shown(v));
                if let Some(&place) = category.as_ref().and_then(|c| categories.get(c)) {
                    let value = row.get(plain.saturating_add(1)).and_then(|v| self.shown(v));
                    if let Some(to) = texts.get_mut(plain.saturating_add(place)) { *to = value; }
                }
                at = at.saturating_add(1);
            }
            let mut row = Vec::new();
            for (text, field) in texts.into_iter().zip(record) { row.push(self.read_as(text, field)?); }
            keep(self, &mut out, row)?;
        }
        Ok(out)
    }
}

/// A string constant for a query that is built here.
fn literal(text: &str) -> String {
    let quoted = text.replace('\'', "''");
    if text.contains('\\') { format!("E'{}'", quoted.replace('\\', "\\\\")) } else { format!("'{}'", quoted) }
}

fn count_of(value: &Value) -> Result<i32, SqlError> {
    match value { Value::Int4(n) => Ok(*n), _ => Err(scalar::bad()) }
}

fn text_of(value: Option<&Value>) -> Result<&str, SqlError> {
    match value { Some(Value::Text(t)) => Ok(t), _ => Err(scalar::bad()) }
}

/// A key whose children are being listed.
struct Node {
    key: String,
    branch: String,
    level: i32,
}

/// `connectby`: the rows below a key, each followed by the rows below it. The
/// names are put into the query as they are written, as PostgreSQL does.
fn connectby(db: &Engine, record: &[rows::Field], args: &[Value]) -> Result<Vec<Row>, SqlError> {
    let serial = matches!(args.get(4), Some(Value::Text(_)));
    let at = |n: usize| args.get(if serial && n >= 3 { n.saturating_add(1) } else { n });
    let relation = text_of(at(0))?;
    let key_field = text_of(at(1))?;
    let parent_field = text_of(at(2))?;
    let order = if serial { Some(text_of(args.get(3))?) } else { None };
    let start = text_of(at(3))?;
    let depth = count_of(at(4).ok_or_else(scalar::bad)?)?;
    let branch = at(5).is_some();
    let delimiter = match at(5) { Some(v) => text_of(Some(v))?, None => "~" };

    let wrong = |detail: String| SqlError::new("42804", "invalid connectby return type".to_string()).with_detail(detail);
    let wanted = 3 + usize::from(branch) + usize::from(serial);
    if record.len() != wanted {
        return Err(wrong(format!("Return row must have {} columns, not {}.", wanted, record.len())));
    }
    let [key, parent, level, rest @ ..] = record else { return Err(scalar::bad()) };
    if level.ty != Int4 || level.domain != 0 {
        return Err(wrong("Third return column (depth) must be type integer.".to_string()));
    }
    if branch && rest.first().is_some_and(|f| f.ty != Text || f.domain != 0) {
        return Err(wrong("Fourth return column (branch) must be type text.".to_string()));
    }
    if serial && rest.last().is_some_and(|f| f.ty != Int4 || f.domain != 0) {
        let which = if branch { "Fifth" } else { "Fourth" };
        return Err(wrong(format!("{} return column (serial) must be type integer.", which)));
    }

    let mut out = Vec::new();
    let mut number = 0i32;
    let mut emit = |out: &mut Vec<Row>, key_text: &str, parent_text: Option<&str>, deep: i32, path: &str| {
        number = number.checked_add(1).ok_or_else(|| SqlError::new("22003", "integer out of range".to_string()))?;
        let mut row = vec![db.read_as(Some(key_text.to_string()), key)?,
            db.read_as(parent_text.map(str::to_string), parent)?, Value::Int4(deep)];
        if branch { row.push(Value::Text(path.to_string())); }
        if serial { row.push(Value::Int4(number)); }
        keep(db, out, row)
    };
    emit(&mut out, start, None, 0, start)?;

    // The keys still to be listed, the next one last: a row is given when it is
    // taken off, so that what is below it comes before its next sibling.
    let mut pending: Vec<(Node, Option<String>)> = Vec::new();
    let mut node = Some(Node { key: start.to_string(), branch: start.to_string(), level: 0 });
    loop {
        db.check_cancel()?;
        if let Some(from) = node.take().filter(|n| depth <= 0 || n.level < depth) {
            if from.level >= MAX_DEPTH {
                return Err(SqlError::new("54001", "stack depth limit exceeded".to_string()));
            }
            let mut query = format!("SELECT {}, {} FROM {} WHERE {} = {} AND {} IS NOT NULL AND {} <> {}",
                key_field, parent_field, relation, parent_field, literal(&from.key), key_field, key_field, parent_field);
            if let Some(order) = order { query.push_str(" ORDER BY "); query.push_str(order); }
            let answer = db.argument_query(&query)?;
            if !answer.rows.is_empty() {
                let [child, above] = answer.columns.as_slice() else {
                    return Err(wrong("Query must return at least two columns.".to_string()));
                };
                for (column, field, what) in [(child, key, "key"), (above, parent, "parent key")] {
                    if let Some((have, want)) = db.unlike(column, field) {
                        return Err(wrong(format!("Source {} type {} does not match return {} type {}.", what, have, what, want)));
                    }
                }
            }
            for row in answer.rows.iter().rev() {
                let Some(text) = row.first().and_then(|v| db.shown(v)) else { continue };
                let next = from.level.checked_add(1).ok_or_else(scalar::bad)?;
                let path = format!("{}{}{}", from.branch, delimiter, text);
                // The parent is the row's own, which need not be the key searched for.
                let above = row.get(1).and_then(|v| db.shown(v));
                db.memory.add(path.len().saturating_add(text.len())
                    .saturating_add(above.as_ref().map_or(0, String::len)))?;
                pending.push((Node { key: text, branch: path, level: next }, above));
            }
        }
        let Some((next, above)) = pending.pop() else { break };
        // As PostgreSQL does: the key, between delimiters, within its ancestors.
        let ancestors = next.branch.get(..next.branch.len().saturating_sub(next.key.len())).unwrap_or("");
        if format!("{}{}", delimiter, ancestors).contains(&format!("{}{}{}", delimiter, next.key, delimiter)) {
            return Err(SqlError::new("42P19", "infinite recursion detected".to_string()));
        }
        emit(&mut out, &next.key, above.as_deref(), next.level, &next.branch)?;
        node = Some(next);
    }
    Ok(out)
}

/// `name(type,type)` of the function of this name with that many arguments, as
/// dependency reports print it.
pub(crate) fn signature(name: &str, arguments: usize) -> Option<String> {
    let all = routines();
    let found = all.iter().find(|f| f.name == name && f.args.len() == arguments)
        .or_else(|| all.iter().find(|f| f.name == name))?;
    Some(format!("function {}({})", name, found.args.iter().map(|t| t.name()).collect::<Vec<_>>().join(",")))
}

impl Engine {
    /// The row types cannot be made over a type that has one of their names.
    /// The first of those names that is taken in `schema`.
    pub(super) fn tablefunc_name_taken(&self, schema: u32) -> Option<String> {
        for n in 2..=4 {
            let name = format!("tablefunc_crosstab_{}", n);
            if self.objects.types.values().any(|t| t.schema == schema && t.name == name)
                || self.tables.values().any(|t| t.schema == schema && t.name == name) {
                return Some(name);
            }
        }
        None
    }

    /// Refuses a statement on a type that goes only with its extension.
    pub(super) fn not_a_member(&self, id: u32) -> Result<(), SqlError> {
        if !member_type(id) { return Ok(()); }
        let mut e = SqlError::new("2BP01", format!("cannot drop type {} because extension {} requires it",
            self.reg_name(2206, id), NAME));
        e.hint = Some(format!("You can drop extension {} instead.", NAME));
        Err(e)
    }

    /// pg_proc rows of the functions.
    pub(super) fn tablefunc_routine_rows(&self, rows: &mut system::Rows) {
        if !self.extension_installed(NAME) { return; }
        let id = |n: u32| Value::Int8(i64::from(n));
        let text = |s: &str| Value::Text(s.to_string());
        for (oid, f) in (FIRST_OID..).zip(routines()) {
            let args: Vec<_> = f.args.iter().map(|t| t.oid().to_string()).collect();
            let result = match f.gives { Gives::Numbers => Float8.oid(), Gives::Record => 2249, Gives::Row(n) => row_type(n) };
            rows.push(&[("oid", id(oid)), ("proname", text(f.name)), ("pronamespace", id(self.extension_schema(NAME))), ("proowner", id(10)),
                ("prolang", id(13)), ("prokind", text("f")), ("prorettype", id(result)),
                ("proargtypes", system::vector(Type::Int8, &args.join(" "))),
                ("pronargs", Value::Int4(i32::try_from(f.args.len()).unwrap_or(0))), ("pronargdefaults", Value::Int4(0)),
                ("provariadic", id(0)), ("prosrc", text(f.source)), ("proisstrict", Value::Bool(true)),
                ("proretset", Value::Bool(true)), ("provolatile", text(if f.gives == Gives::Numbers { "v" } else { "s" })),
                ("prosecdef", Value::Bool(false)), ("proparallel", text("u")), ("procost", Value::Int4(1)),
                ("prorows", Value::Int4(1000)), ("prosupport", id(0))]);
        }
    }

    /// `pg_get_function_result` and `..._arguments` of a function.
    pub(super) fn tablefunc_definition(&self, oid: u32, kind: &str) -> Option<String> {
        if !self.extension_installed(NAME) { return None; }
        let f = routines().into_iter().nth(usize::try_from(oid.checked_sub(FIRST_OID)?).ok()?)?;
        let result = match f.gives {
            Gives::Numbers => format!("SETOF {}", Float8.name()),
            Gives::Record => "SETOF record".to_string(),
            Gives::Row(n) => format!("SETOF {}", self.extension_shown(NAME, &format!("tablefunc_crosstab_{}", n))),
        };
        let args = f.args.iter().map(|t| t.name()).collect::<Vec<_>>().join(", ");
        match kind {
            "pg_get_function_result" => Some(result),
            "pg_get_function_arguments" | "pg_get_function_identity_arguments" => Some(args),
            "pg_get_functiondef" => {
                let volatility = if f.gives == Gives::Numbers { "v" } else { "s" };
                Some(self.extension_source(NAME, f.name, &result, &args, f.source, volatility, false))
            }
            _ => None,
        }
    }
}
