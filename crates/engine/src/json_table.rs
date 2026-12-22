//! JSON_TABLE: rows from the items of a path, a column per query, and nested
//! paths joined to their parent row one after another.
use super::*;
use json_eval::{Behavior, Form, Query};
use json_sql::{Output, Words};

/// Rows one call may make.
const MAX_ROWS: usize = 10_000_000;

#[derive(Clone, Debug, PartialEq)]
enum Column {
    Ordinality,
    /// The clauses, the path, and the DEFAULT expressions of ON EMPTY and ON ERROR.
    Query(Query, json::JsonPath, Vec<Bound>),
}

#[derive(Clone, Debug, PartialEq)]
struct Node {
    path: json::JsonPath,
    /// The output columns this path fills.
    columns: Vec<(usize, Column)>,
    nested: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Table {
    root: Node,
    width: usize,
    /// ERROR ON ERROR: a failing path raises where it would give no rows.
    strict: bool,
}

fn path(expr: &sql::Expr) -> Result<json::JsonPath, SqlError> {
    let sql::ExprKind::String(text) = &expr.kind else { return Err(scalar::bad()); };
    Ok(json::JsonPath::parse(text).map_err(|e| e.or_at(expr.position))?)
}

impl Engine {
    /// The columns of one level. PostgreSQL puts a level's own columns before
    /// those of its nested paths.
    fn json_node(&self, b: &mut Binder, source: &sql::Expr, items: &[sql::Expr], alias: &str, slots: &mut Vec<join::Slot>)
        -> Result<Node, SqlError> {
        let path = path(source)?;
        let mut columns = Vec::new();
        let mut children = Vec::new();
        for item in items {
            let sql::ExprKind::Function { name, args, .. } = &item.kind else { return Err(scalar::bad()); };
            let words = Words::read(name).ok_or_else(scalar::bad)?;
            if words.form() == "nested" {
                children.push(args);
                continue;
            }
            let mut args = args.iter();
            let Some(sql::Expr { kind: sql::ExprKind::String(column), .. }) = args.next() else { return Err(scalar::bad()); };
            let index = slots.len();
            let (out, made) = if words.has("ord") {
                (Output::plain(Type::Int4), Column::Ordinality)
            } else {
                let out = b.json_type(args.next().ok_or_else(scalar::bad)?)?;
                let column_path = self::path(args.next().ok_or_else(scalar::bad)?)?;
                let structured = matches!(out.ty, Type::Json | Type::Jsonb) || out.ty.element().is_some()
                    || matches!(out.ty, Type::Named(_)) && self.row_columns(out.ty.oid()).is_some();
                let form = if words.has("exists") { Form::Exists }
                    else if words.has("format") || words.get("wrap").is_some() || words.has("quotes=omit") || structured { Form::Query }
                    else { Form::Value };
                if form == Form::Value {
                    for clause in ["empty", "error"] {
                        if matches!(words.get(clause), Some("emptyarray" | "emptyobject")) {
                            let upper = clause.to_ascii_uppercase();
                            let at = words.number(&format!("at_{}", clause)).unwrap_or(item.position);
                            return Err(SqlError::at("42601", format!("invalid ON {} behavior for column \"{}\"", upper, column), at)
                                .with_detail(format!("Only ERROR, NULL, or DEFAULT expression is allowed in ON {} for scalar columns.", upper)));
                        }
                    }
                }
                let mut defaults = Vec::new();
                for expr in args { defaults.push(b.json_default(expr, out)?); }
                (out, Column::Query(Query::read(form, words, out, Some(column.clone())), column_path, defaults))
            };
            let typmod = out.modifier.and_then(|n| i32::try_from(n).ok()).and_then(|n| n.checked_add(4)).unwrap_or(-1);
            slots.push(join::Slot { wire: None, name: column.clone(), table: alias.to_string(), ty: out.ty, typmod, origin: None });
            columns.push((index, made));
        }
        let mut nested = Vec::new();
        for args in children {
            let (first, rest) = args.split_first().ok_or_else(scalar::bad)?;
            nested.push(self.json_node(b, first, rest, alias, slots)?);
        }
        Ok(Node { path, columns, nested })
    }

    /// Binds `#json table`: the document, the root path, the PASSING names and
    /// values, then the columns.
    pub(crate) fn json_table(&self, b: &mut Binder, name: &str, args: &[sql::Expr], alias: &str, pos: usize)
        -> Result<(srf::Function, Vec<join::Slot>), SqlError> {
        let words = Words::read(name).ok_or_else(scalar::bad)?;
        let [document, root, rest @ ..] = args else { return Err(scalar::bad()); };
        let mut bound = vec![b.json_context(document)?];
        let pairs = words.number("vars").unwrap_or(0).saturating_mul(2);
        let (passing, columns) = (rest.get(..pairs).ok_or_else(scalar::bad)?, rest.get(pairs..).ok_or_else(scalar::bad)?);
        for expr in passing {
            let value = b.bind(expr)?;
            bound.push(if value.ty == Type::Unknown { b.coerce_implicit(value, Type::Text)? } else { value });
        }
        let mut slots = Vec::new();
        let node = self.json_node(b, root, columns, alias, &mut slots)?;
        let table = Table { root: node, width: slots.len(), strict: words.has("error=error") };
        let function = srf::Function { pos, name: name.to_string(), args: bound, user: None, record: Vec::new(),
            table: Some(Box::new(table)) };
        Ok((function, slots))
    }

    pub(crate) fn json_table_rows(&self, engine: &Execution, table: &Table, args: &[Bound], outer: &[Value], finished: &[Value])
        -> Result<Vec<Row>, SqlError> {
        let mut values = Vec::new();
        for a in args { values.push(eval::eval(engine, a, outer, finished)?); }
        let Some(doc) = values.first().filter(|v| !v.is_null()) else { return Ok(Vec::new()); };
        let doc = self.json_context_item(doc)?;
        let vars = self.json_passing(values.get(1..).unwrap_or(&[]))?;
        let mut rows = Vec::new();
        let walk = Walk { engine, strict: table.strict, vars: vars.as_ref(), outer, finished };
        walk.node(&table.root, &doc, &vec![Value::Null; table.width], &mut rows)?;
        Ok(rows)
    }
}

struct Walk<'a, 'b> {
    engine: &'a Execution<'b>,
    strict: bool,
    vars: Option<&'a json::Jsonb>,
    outer: &'a [Value],
    finished: &'a [Value],
}

impl Walk<'_, '_> {
    /// Appends the rows of one path under `parent`. The parser bounds the depth.
    fn node(&self, node: &Node, doc: &json::Jsonb, parent: &[Value], out: &mut Vec<Row>) -> Result<(), SqlError> {
        let db = self.engine.engine;
        let items = match node.path.query(doc, self.vars, false) {
            Ok(items) => items,
            Err(e) if self.strict => return Err(e),
            Err(_) => return Ok(()),
        };
        for (n, item) in items.iter().enumerate() {
            db.check_cancel()?;
            let mut row = parent.to_vec();
            for (index, column) in &node.columns {
                let value = match column {
                    Column::Ordinality => Value::Int4(i32::try_from(n.saturating_add(1)).unwrap_or(i32::MAX)),
                    Column::Query(q, path, defaults) => {
                        let default = |empty: bool| {
                            let skip = usize::from(!empty && q.on_empty == Some(Behavior::Default));
                            eval::eval(self.engine, defaults.get(skip).ok_or_else(scalar::bad)?, self.outer, self.finished)
                        };
                        db.json_query(q, item, path, self.vars, &default)?
                    }
                };
                *row.get_mut(*index).ok_or_else(scalar::bad)? = value;
            }
            let before = out.len();
            for nested in &node.nested { self.node(nested, item, &row, out)?; }
            if out.len() == before { out.push(row); }
            if out.len() > MAX_ROWS { return Err(SqlError::new("54000", "JSON_TABLE returns too many rows".to_string())); }
        }
        Ok(())
    }
}
