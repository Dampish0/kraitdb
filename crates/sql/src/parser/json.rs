//! SQL/JSON syntax. Every form becomes an ordinary call whose name starts with
//! `#json` and lists its clauses as words, `#json <form> [flag | key=value]...`,
//! so stored definitions, column renames and tree walks need nothing new. A
//! `returning` word makes the first argument a cast of NULL to the named type.

use super::*;

/// How PostgreSQL names the forms in messages and output columns.
fn label(form: &str) -> String {
    form.to_ascii_uppercase()
}

impl<'a> Parser<'a> {
    fn call(&self, name: String, args: Vec<Expr>, position: usize) -> Result<Expr, SqlError> {
        self.node(ExprKind::Function { name, args, star: false, distinct: false,builtin:false }, position)
    }

    fn text_node(&self, text: String, position: usize) -> Result<Expr, SqlError> {
        self.node(ExprKind::String(text), position)
    }

    /// `None` where the call is an ordinary one, with the position unchanged.
    pub(super) fn json_call(&mut self, name: &str, position: usize) -> Result<Option<Expr>, SqlError> {
        let save = self.pos;
        match name {
            "json_object" => {
                if self.is(&TokenKind::RParen) || self.is_kw("returning") && !matches!(self.peek_n(1).kind, TokenKind::Comma | TokenKind::RParen)
                    || (self.is_kw("with") || self.is_kw("without")) && self.is_kw_n(1, "unique") {
                    return self.json_object(Vec::new(), position).map(Some);
                }
                if self.is_kw("variadic") { return Ok(None); }
                let first = self.expr()?;
                if self.is(&TokenKind::Colon) || self.is_kw("value") {
                    return self.json_object(vec![first], position).map(Some);
                }
                self.pos = save;
                Ok(None)
            }
            "json_array" => self.json_array(position).map(Some),
            "json" => {
                let operand = self.json_input()?;
                let mut name = String::from("#json parse");
                if self.unique_keys()? { name.push_str(" unique"); }
                self.expect(&TokenKind::RParen)?;
                self.call(name, vec![operand], position).map(Some)
            }
            "json_scalar" => {
                let operand = self.expr()?;
                self.expect(&TokenKind::RParen)?;
                self.call(String::from("#json scalar"), vec![operand], position).map(Some)
            }
            "json_serialize" => {
                let operand = self.json_input()?;
                let mut name = String::from("#json serialize");
                let mut args = vec![operand];
                if let Some(cast) = self.json_returning()? {
                    name.push_str(" returning");
                    args.insert(0, cast);
                }
                self.expect(&TokenKind::RParen)?;
                self.call(name, args, position).map(Some)
            }
            "json_arrayagg" => self.json_aggregate(false, position).map(Some),
            "json_objectagg" => self.json_aggregate(true, position).map(Some),
            "json_exists" => self.json_query_call("exists", position).map(Some),
            "json_value" => self.json_query_call("value", position).map(Some),
            "json_query" => self.json_query_call("query", position).map(Some),
            "json_table" => self.json_table(position).map(Some),
            _ => Ok(None),
        }
    }

    /// An expression, perhaps with `FORMAT JSON [ENCODING name]`.
    fn json_input(&mut self) -> Result<Expr, SqlError> {
        let value = self.expr()?;
        let at = self.start();
        if let Some(encoding) = self.format_json()? {
            return self.call(format!("#json format{}", encoding), vec![value], at);
        }
        Ok(value)
    }

    /// `FORMAT JSON`, giving the words that say which `ENCODING` was named.
    fn format_json(&mut self) -> Result<Option<&'static str>, SqlError> {
        if !(self.is_kw("format") && self.is_kw_n(1, "json")) { return Ok(None); }
        self.bump();
        self.bump();
        if self.eat_kw("encoding") {
            let name = self.label()?;
            return match name.to_ascii_lowercase().as_str() {
                "utf8" => Ok(Some(" encoding=utf8")),
                "utf16" | "utf32" => Ok(Some(" encoding=wide")),
                _ => Err(SqlError::new("22023", format!("unrecognized JSON encoding: {}", name))),
            };
        }
        Ok(Some(""))
    }

    /// `RETURNING type [FORMAT JSON]`, as a cast of NULL.
    fn json_returning(&mut self) -> Result<Option<Expr>, SqlError> {
        if !self.is_kw("returning") { return Ok(None); }
        self.bump();
        let at = self.start();
        let type_name = self.type_name()?;
        self.format_json()?;
        let null = self.node(ExprKind::Null, at)?;
        self.node(ExprKind::Cast { operand: Box::new(null), type_name }, at).map(Some)
    }

    fn unique_keys(&mut self) -> Result<bool, SqlError> {
        if !(self.is_kw("with") || self.is_kw("without")) || !self.is_kw_n(1, "unique") { return Ok(false); }
        let with = self.bump().kind;
        self.bump();
        self.eat_kw("keys");
        Ok(matches!(with, TokenKind::Word { text, .. } if text == "with"))
    }

    /// `NULL ON NULL` gives false, `ABSENT ON NULL` true.
    fn null_clause(&mut self) -> Result<Option<bool>, SqlError> {
        if !(self.is_kw("null") || self.is_kw("absent")) || !self.is_kw_n(1, "on") { return Ok(None); }
        let absent = self.is_kw("absent");
        self.bump();
        self.bump();
        self.expect_kw("null")?;
        Ok(Some(absent))
    }

    /// The pair after its key.
    fn pair_value(&mut self) -> Result<Expr, SqlError> {
        if !self.eat(&TokenKind::Colon) { self.expect_kw("value")?; }
        self.json_input()
    }

    fn json_object(&mut self, key: Vec<Expr>, position: usize) -> Result<Expr, SqlError> {
        let mut args = Vec::new();
        for first in key {
            args.push(first);
            args.push(self.pair_value()?);
            while self.eat(&TokenKind::Comma) {
                args.push(self.expr()?);
                args.push(self.pair_value()?);
            }
        }
        let mut name = String::from("#json object");
        if self.null_clause()? == Some(true) { name.push_str(" absent"); }
        if self.unique_keys()? { name.push_str(" unique"); }
        if let Some(cast) = self.json_returning()? {
            name.push_str(" returning");
            args.insert(0, cast);
        }
        self.expect(&TokenKind::RParen)?;
        self.call(name, args, position)
    }

    fn json_array(&mut self, position: usize) -> Result<Expr, SqlError> {
        let mut args = Vec::new();
        let mut name;
        if self.query_start() {
            if self.query_depth >= 16 { return Err(too_deep(self.start())); }
            self.enter()?;
            self.query_depth += 1;
            let query = self.select()?;
            self.query_depth -= 1;
            self.leave();
            name = String::from("#json arrayquery");
            if self.format_json()?.is_some() { name.push_str(" format"); }
            args.push(self.node(ExprKind::ArrayQuery(Box::new(query)), position)?);
        } else {
            name = String::from("#json array");
            if !self.is(&TokenKind::RParen) && !self.is_kw("returning") && !(self.is_kw_n(1, "on") && (self.is_kw("null") || self.is_kw("absent"))) {
                args.push(self.json_input()?);
                while self.eat(&TokenKind::Comma) { args.push(self.json_input()?); }
            }
            if self.null_clause()? == Some(false) { name.push_str(" null"); }
        }
        if let Some(cast) = self.json_returning()? {
            name.push_str(" returning");
            args.insert(0, cast);
        }
        self.expect(&TokenKind::RParen)?;
        self.call(name, args, position)
    }

    /// The aggregate is one of the `json[b]_*agg*` functions, inside a node
    /// that keeps its name and RETURNING type.
    fn json_aggregate(&mut self, object: bool, position: usize) -> Result<Expr, SqlError> {
        let mut args = Vec::new();
        if object {
            args.push(self.expr()?);
            args.push(self.pair_value()?);
        } else {
            args.push(self.json_input()?);
        }
        let mut options = Options::default();
        if !object && self.is_kw("order") { options.order = self.order_list()?; }
        let nulls = self.null_clause()?;
        let unique = object && self.unique_keys()?;
        let returning = self.json_returning()?;
        self.expect(&TokenKind::RParen)?;
        if self.eat_kw("filter") {
            self.expect(&TokenKind::LParen)?;
            self.expect_kw("where")?;
            options.filter = Some(self.expr()?);
            self.expect(&TokenKind::RParen)?;
        }
        if self.eat_kw("over") {
            options.over = Some(if self.is(&TokenKind::LParen) { self.window()? }
                else { Window { base: Some(self.col_id()?), direct: true, ..Window::default() } });
        }
        let jsonb = matches!(&returning, Some(Expr { kind: ExprKind::Cast { type_name, .. }, .. }) if type_name.name == "jsonb");
        let mut function = String::from(if jsonb { "jsonb_" } else { "json_" });
        function.push_str(if object { "object_agg" } else { "agg" });
        if unique { function.push_str("_unique"); }
        if nulls == Some(true) || !object && nulls.is_none() { function.push_str("_strict"); }
        let mut call = self.call(function, args, position)?;
        if !options.order.is_empty() || options.filter.is_some() || options.over.is_some() {
            call = self.node(ExprKind::Modified(Box::new(call), Box::new(options)), position)?;
        }
        let mut name = String::from(if object { "#json json_objectagg" } else { "#json json_arrayagg" });
        let mut outer = vec![call];
        if let Some(cast) = returning {
            name.push_str(" returning");
            outer.insert(0, cast);
        }
        self.call(name, outer, position)
    }

    /// `x IS [NOT] JSON ...`, after `JSON`.
    pub(super) fn is_json(&mut self, operand: Expr, position: usize) -> Result<Expr, SqlError> {
        let mut name = String::from("#json is");
        for kind in ["value", "scalar", "array", "object"] {
            if self.eat_kw(kind) {
                if kind != "value" { name.push_str(&format!(" type={}", kind)); }
                break;
            }
        }
        if self.unique_keys()? { name.push_str(" unique"); }
        self.call(name, vec![operand], position)
    }

    fn passing(&mut self, args: &mut Vec<Expr>) -> Result<usize, SqlError> {
        if !self.eat_kw("passing") { return Ok(0); }
        let mut count = 0usize;
        loop {
            let value = self.json_input()?;
            self.expect_kw("as")?;
            let at = self.start();
            let name = self.label()?;
            args.push(self.text_node(name, at)?);
            args.push(value);
            count = count.saturating_add(1);
            if !self.eat(&TokenKind::Comma) { return Ok(count); }
        }
    }

    /// A behavior before `ON`: its word and, for `DEFAULT`, the expression.
    fn behavior(&mut self) -> Result<Option<(&'static str, Option<Expr>)>, SqlError> {
        let words = ["error", "null", "true", "false", "unknown"];
        if let Some(w) = words.into_iter().find(|w| self.is_kw(w)) {
            self.bump();
            return Ok(Some((w, None)));
        }
        if self.eat_kw("empty") {
            return Ok(Some((if self.eat_kw("object") { "emptyobject" } else { self.eat_kw("array"); "emptyarray" }, None)));
        }
        if self.eat_kw("default") { return Ok(Some(("default", Some(self.expr()?)))); }
        Ok(None)
    }

    /// `[behavior ON EMPTY] [behavior ON ERROR]`. `column` names a JSON_TABLE
    /// column in the message; `form` decides what each may be.
    fn behaviors(&mut self, form: &str, column: Option<&str>, name: &mut String, args: &mut Vec<Expr>) -> Result<(), SqlError> {
        let mut seen_error = false;
        let mut seen_empty = false;
        while !seen_error {
            let at = self.start();
            let Some((word, default)) = self.behavior()? else { return Ok(()); };
            self.expect_kw("on")?;
            let clause = if !seen_empty && form != "exists" && form != "table" && self.eat_kw("empty") {
                seen_empty = true;
                "empty"
            } else {
                self.expect_kw("error")?;
                seen_error = true;
                "error"
            };
            let (ok, allowed) = match form {
                "exists" => (matches!(word, "error" | "true" | "false" | "unknown"), "ERROR, TRUE, FALSE, or UNKNOWN is"),
                "value" => (matches!(word, "error" | "null" | "default"), "ERROR, NULL, or DEFAULT expression is"),
                "table" => (matches!(word, "error" | "emptyarray"), "EMPTY [ ARRAY ] or ERROR is"),
                _ => (matches!(word, "error" | "null" | "emptyarray" | "emptyobject" | "default"),
                    "ERROR, NULL, EMPTY ARRAY, EMPTY OBJECT, or DEFAULT expression is"),
            };
            if !ok {
                let of = column.map_or_else(String::new, |c| format!(" for column \"{}\"", c));
                let detail = if form == "table" { format!("Only {} allowed in the top-level ON ERROR clause.", allowed) }
                    else if column.is_some() { format!("Only {} allowed in ON {} for {} columns.", allowed, label(clause),
                        match form { "exists" => "EXISTS", "value" => "scalar", _ => "formatted" }) }
                    else { format!("Only {} allowed in ON {} for JSON_{}().", allowed, label(clause), label(form)) };
                return Err(SqlError::at("42601", format!("invalid ON {} behavior{}", label(clause), of), at).with_detail(detail));
            }
            name.push_str(&format!(" {}={}", clause, word));
            // The binder refuses these on a scalar column, pointing here.
            if column.is_some() && word.starts_with("empty") { name.push_str(&format!(" at_{}={}", clause, at)); }
            args.extend(default);
        }
        Ok(())
    }

    /// `WITH|WITHOUT [..] WRAPPER` and `KEEP|OMIT QUOTES`.
    fn wrapping(&mut self, name: &mut String, position: usize) -> Result<bool, SqlError> {
        let mut wrapped = false;
        let mut found = false;
        if self.is_kw("with") || self.is_kw("without") {
            let with = self.eat_kw("with");
            if !with { self.bump(); }
            let conditional = with && self.eat_kw("conditional");
            if with && !conditional { self.eat_kw("unconditional"); }
            self.eat_kw("array");
            self.expect_kw("wrapper")?;
            wrapped = with;
            found = true;
            if with { name.push_str(if conditional { " wrap=cond" } else { " wrap=uncond" }); }
        }
        if self.is_kw("keep") || self.is_kw("omit") {
            let omit = self.eat_kw("omit");
            if !omit { self.bump(); }
            self.expect_kw("quotes")?;
            if self.eat_kw("on") {
                self.expect_kw("scalar")?;
                self.expect_kw("string")?;
            }
            if wrapped {
                return Err(SqlError::at("42601", String::from("SQL/JSON QUOTES behavior must not be specified when WITH WRAPPER is used"), position));
            }
            found = true;
            if omit { name.push_str(" quotes=omit"); }
        }
        Ok(found)
    }

    /// JSON_EXISTS, JSON_VALUE and JSON_QUERY. The arguments are the type, the
    /// document, the path, a name and value for each PASSING, then the DEFAULTs.
    fn json_query_call(&mut self, form: &str, position: usize) -> Result<Expr, SqlError> {
        let mut args = vec![self.json_input()?];
        self.expect(&TokenKind::Comma)?;
        args.push(self.expr()?);
        let vars = self.passing(&mut args)?;
        let mut name = format!("#json {}", form);
        if vars > 0 { name.push_str(&format!(" vars={}", vars)); }
        if form != "exists" {
            if let Some(cast) = self.json_returning()? {
                name.push_str(" returning");
                args.insert(0, cast);
            }
        }
        if form == "query" { self.wrapping(&mut name, position)?; }
        self.behaviors(form, None, &mut name, &mut args)?;
        self.expect(&TokenKind::RParen)?;
        self.call(name, args, position)
    }

    /// A JSON_TABLE path, which must be a string constant.
    fn table_path(&mut self) -> Result<Expr, SqlError> {
        let at = self.start();
        let TokenKind::String(path) = self.peek().kind.clone() else { return Err(self.unexpected()); };
        self.bump();
        if self.op().is_some() {
            return Err(SqlError::at("0A000", String::from("only string constants are supported in JSON_TABLE path specification"), at));
        }
        self.text_node(path, at)
    }

    fn declare(&self, names: &mut Vec<String>, name: String, position: usize) -> Result<(), SqlError> {
        if names.contains(&name) {
            return Err(SqlError::at("42712", format!("duplicate JSON_TABLE column or path name: {}", name), position));
        }
        names.push(name);
        Ok(())
    }

    fn json_table(&mut self, position: usize) -> Result<Expr, SqlError> {
        let mut args = vec![self.json_input()?];
        self.expect(&TokenKind::Comma)?;
        args.push(self.table_path()?);
        let mut names = Vec::new();
        if self.eat_kw("as") {
            let at = self.start();
            let name = self.col_id()?.name;
            self.declare(&mut names, name, at)?;
        }
        let vars = self.passing(&mut args)?;
        let mut name = String::from("#json table");
        if vars > 0 { name.push_str(&format!(" vars={}", vars)); }
        self.json_columns(&mut args, &mut names)?;
        let mut defaults = Vec::new();
        self.behaviors("table", None, &mut name, &mut defaults)?;
        self.expect(&TokenKind::RParen)?;
        self.call(name, args, position)
    }

    /// `COLUMNS (...)`, appending a `#json col` or `#json nested` call each.
    fn json_columns(&mut self, out: &mut Vec<Expr>, names: &mut Vec<String>) -> Result<(), SqlError> {
        self.expect_kw("columns")?;
        self.expect(&TokenKind::LParen)?;
        loop {
            let at = self.start();
            if self.is_kw("nested") && (matches!(self.peek_n(1).kind, TokenKind::String(_)) || self.is_kw_n(1, "path")) {
                self.bump();
                self.eat_kw("path");
                let mut args = vec![self.table_path()?];
                if self.eat_kw("as") {
                    let at = self.start();
                    let name = self.col_id()?.name;
                    self.declare(names, name, at)?;
                }
                self.enter()?;
                let nested = self.json_columns(&mut args, names);
                self.leave();
                nested?;
                out.push(self.call(String::from("#json nested"), args, at)?);
            } else {
                out.push(self.json_column(names)?);
            }
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)
    }

    /// The arguments are the name, the type, the path and the DEFAULTs.
    fn json_column(&mut self, names: &mut Vec<String>) -> Result<Expr, SqlError> {
        let at = self.start();
        let column = self.col_id()?.name;
        self.declare(names, column.clone(), at)?;
        let mut args = vec![self.text_node(column.clone(), at)?];
        if self.eat_kw("for") {
            self.expect_kw("ordinality")?;
            return self.call(String::from("#json col ord"), args, at);
        }
        let type_at = self.start();
        let type_name = self.type_name()?;
        let null = self.node(ExprKind::Null, type_at)?;
        args.push(self.node(ExprKind::Cast { operand: Box::new(null), type_name }, type_at)?);
        let exists = self.eat_kw("exists");
        let format = !exists && self.format_json()?.is_some();
        if self.eat_kw("path") {
            args.push(self.table_path()?);
        } else {
            let quoted = column.replace('\\', "\\\\").replace('"', "\\\"");
            args.push(self.text_node(format!("$.\"{}\"", quoted), at)?);
        }
        let mut name = String::from("#json col");
        if format { name.push_str(" format"); }
        let form = if exists { "exists" } else {
            let wrapping = self.wrapping(&mut name, at)?;
            if format || wrapping { "query" } else { "value" }
        };
        if exists { name.push_str(" exists"); }
        // A plain column takes JSON_QUERY's behaviors if its type turns out to
        // need them, which only the binder knows.
        let checked = if form == "value" { "query" } else { form };
        self.behaviors(checked, Some(&column), &mut name, &mut args)?;
        self.call(name, args, at)
    }
}
