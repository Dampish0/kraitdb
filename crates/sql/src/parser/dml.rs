//! INSERT, UPDATE, DELETE, MERGE and COPY.

use super::*;

/// DEFAULT fills whole columns only.
fn no_default(name: &str, column: &Ident) -> SqlError {
    let element = name.starts_with("#set") || name.split('\0').nth(2).map_or(false,|s| s.starts_with('['));
    SqlError::at("0A000",if element { "cannot set an array element to DEFAULT" } else { "cannot set a subfield to DEFAULT" }.to_string(),
        column.position)
}

impl<'a> Parser<'a> {
    pub(super) fn copy_value(&mut self) -> Result<String, SqlError> {
        self.eat_kw("as");
        let value = match self.peek().kind.clone() {
            TokenKind::String(s) | TokenKind::Word { text: s, .. } | TokenKind::Number(s) => s,
            _ => return Err(self.unexpected()),
        };
        self.bump();
        Ok(value)
    }

    pub(super) fn copy_byte(&mut self, option: &str) -> Result<u8, SqlError> {
        match self.copy_value()?.as_bytes() {
            [byte] => Ok(*byte),
            _ => Err(SqlError::new("0A000", format!("COPY {} must be a single one-byte character", option))),
        }
    }

    pub(super) fn copy_statement(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        let mut binary = self.eat_kw("binary");
        if binary && self.is(&TokenKind::LParen) { return Err(self.unexpected()); }
        let source = if self.eat(&TokenKind::LParen) {
            CopySource::Query(self.subquery().map_err(|e| if e.message == "SELECT ... INTO is not allowed here" {
                SqlError::new("0A000", String::from("COPY (SELECT INTO) is not supported"))
            } else { e })?)
        } else {
            let table = self.qualified_name()?;
            let columns = if self.is(&TokenKind::LParen) { Some(self.name_list()?) } else { None };
            CopySource::Table(table, columns)
        };
        let input = self.eat_kw("from");
        if !input { self.expect_kw("to")?; }
        if input && matches!(source, CopySource::Query(_)) { return Err(self.unexpected()); }
        if matches!(self.peek().kind, TokenKind::String(_)) || self.is_kw("program") {
            return Err(unsupported("server-side COPY", self.start()));
        }
        self.expect_kw(if input { "stdin" } else { "stdout" })?;
        self.eat_kw("with");
        let modern = self.eat(&TokenKind::LParen);
        let mut csv = false;
        let mut header = false;
        let mut delimiter = None;
        let mut quote = None;
        let mut escape = None;
        let mut null = None;
        let mut force = None;
        let mut seen = std::collections::BTreeSet::new();
        if binary { seen.insert(String::from("format")); }
        while modern || !(self.at_eof() || self.is(&TokenKind::Semicolon)) {
            let at = self.start();
            let option = self.keyword().ok_or_else(|| self.unexpected())?.to_string();
            self.bump();
            // The old spellings name a format by itself.
            let format = option == "csv" || option == "binary";
            if !seen.insert(if format && !modern { String::from("format") } else { option.clone() }) {
                return Err(SqlError::at("42601", String::from("conflicting or redundant options"), at));
            }
            match option.as_str() {
                "csv" if !modern => csv = true,
                "binary" if !modern => binary = true,
                "format" => match self.copy_value()?.as_str() {
                    "csv" => csv = true,
                    "binary" => binary = true,
                    "text" => {}
                    other => return Err(SqlError::at("22023", format!("COPY format \"{}\" not recognized", other), at)),
                },
                "delimiter" => delimiter = Some(self.copy_byte("delimiter")?),
                "null" => null = Some(self.copy_value()?),
                "quote" => quote = Some(self.copy_byte("quote")?),
                "escape" => escape = Some(self.copy_byte("escape")?),
                "header" | "freeze" => {
                    let enabled = if modern && !self.is(&TokenKind::Comma) && !self.is(&TokenKind::RParen) {
                        match self.copy_value()?.to_ascii_lowercase().as_str() {
                            "true" | "on" | "yes" | "1" => true,
                            "false" | "off" | "no" | "0" => false,
                            _ => return Err(SqlError::at("22P02", format!("invalid value for {}", option.to_ascii_uppercase()), at)),
                        }
                    } else { true };
                    if option == "header" {
                        header = enabled;
                    } else if enabled && !input {
                        return Err(SqlError::new("0A000", String::from("COPY FREEZE is only available using COPY FROM")));
                    }
                    // M1 stores no MVCC tuple headers, so all loaded rows
                    // already have the same lifetime as frozen rows.
                }
                "force_quote" | "force" => {
                    if option == "force" { self.expect_kw("quote")?; }
                    force = Some(if self.is_op("*") { self.bump(); Vec::new() }
                        else if modern { self.name_list()? }
                        else {
                            let mut names = vec![self.col_id()?];
                            while self.eat(&TokenKind::Comma) { names.push(self.col_id()?); }
                            names
                        });
                }
                _ => return Err(SqlError::at("42601", format!("option \"{}\" not recognized", option), at)),
            }
            if modern && !self.eat(&TokenKind::Comma) { self.expect(&TokenKind::RParen)?; break; }
        }
        if binary {
            for (given, code, name) in [(delimiter.is_some(), "42601", "DELIMITER"), (null.is_some(), "42601", "NULL"), (header, "0A000", "HEADER")] {
                if given { return Err(SqlError::new(code, format!("cannot specify {} in BINARY mode", name))); }
            }
        }
        if !csv {
            for (given, name) in [(quote.is_some(), "QUOTE"), (escape.is_some(), "ESCAPE"), (force.is_some(), "FORCE_QUOTE")] {
                if given { return Err(SqlError::new("0A000", format!("COPY {} requires CSV mode", name))); }
            }
        }
        if input && force.is_some() {
            return Err(SqlError::new("0A000", String::from("COPY FORCE_QUOTE cannot be used with COPY FROM")));
        }
        let delimiter = delimiter.unwrap_or(if csv { b',' } else { b'\t' });
        let quote = quote.unwrap_or(b'"');
        let escape = escape.unwrap_or(quote);
        let null = null.unwrap_or_else(|| String::from(if csv { "" } else { "\\N" }));
        if matches!(delimiter, b'\n' | b'\r') || (!csv && b"\\.abcdefghijklmnopqrstuvwxyz0123456789".contains(&delimiter)) {
            return Err(SqlError::new("0A000", String::from("COPY delimiter cannot be used")));
        }
        if csv && delimiter == quote {
            return Err(SqlError::new("0A000", String::from("COPY delimiter and quote must be different")));
        }
        if null.bytes().any(|b| b == delimiter || b == b'\n' || b == b'\r' || (csv && b == quote)) {
            return Err(SqlError::new("0A000", String::from("invalid COPY null representation")));
        }
        Ok(Statement::Copy(CopyStatement { source, input, binary, csv, header, delimiter, quote, escape, null, force }))
    }

    pub(super) fn name_list(&mut self) -> Result<Vec<Ident>, SqlError> {
        self.expect(&TokenKind::LParen)?;
        let mut names = vec![self.col_id()?];
        while self.eat(&TokenKind::Comma) { names.push(self.col_id()?); }
        self.expect(&TokenKind::RParen)?;
        Ok(names)
    }

    pub(super) fn value_or_default(&mut self) -> Result<Expr, SqlError> {
        if self.is_kw("default") {
            let position = self.bump().start;
            return self.node(ExprKind::Default, position);
        }
        self.expr()
    }

    /// INSERT with subscripted targets: each written value becomes an
    /// assignment to its place in the column's empty value. Several places
    /// of one column follow each other in one value.
    /// The rest of an assignment's target after its column: subscripts, fields
    /// or a path of both, as a call that still lacks the new value. `table` is
    /// the target's name in UPDATE; INSERT starts from NULL.
    fn place(&mut self, column: &Ident, table: Option<&str>) -> Result<Option<(String,Vec<Expr>)>, SqlError> {
        if !self.is(&TokenKind::LBracket) && !self.is(&TokenKind::Dot) { return Ok(None); }
        // Only the synthesized base belongs to the target. An unqualified base
        // would be ambiguous in self joins and upserts.
        let base = self.node(match table {
            Some(t) => ExprKind::Column { table: Some(t.to_string()),name: column.name.clone() },
            None => ExprKind::Null,
        },column.position)?;
        let mut args = vec![base];
        let mut steps: Vec<String> = Vec::new();
        loop {
            if self.eat(&TokenKind::Dot) {
                steps.push(format!(".{}",self.label()?));
            } else if self.is(&TokenKind::LBracket) {
                let base = self.node(ExprKind::Null,column.position)?;
                let (axes,subs) = self.subscripts(base,"[")?;
                args.extend(subs.into_iter().skip(1));
                steps.push(axes);
            } else { break; }
        }
        let name = match steps.as_slice() {
            [only] if only.starts_with('[') => format!("#set{}",only.get(1..).unwrap_or("")),
            _ => format!("#put\0{}\0{}",column.name,steps.join("\0")),
        };
        Ok(Some((name,args)))
    }

    /// `(target, ...)`, the columns and the rest of each target.
    fn target_list(&mut self, table: Option<&str>) -> Result<(Vec<Ident>,Vec<Option<(String,Vec<Expr>)>>), SqlError> {
        self.expect(&TokenKind::LParen)?;
        let mut columns = Vec::new();
        let mut places = Vec::new();
        loop {
            let column = self.col_id()?;
            places.push(self.place(&column,table)?);
            columns.push(column);
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        Ok((columns,places))
    }

    /// The new value of a target.
    fn placed(&mut self, column: &Ident, place: Option<(String,Vec<Expr>)>, value: Expr) -> Result<Expr, SqlError> {
        let Some((name,mut args)) = place else { return Ok(value); };
        if matches!(value.kind,ExprKind::Default) { return Err(no_default(&name,column)); }
        args.push(value);
        self.node(ExprKind::Function { name,args,star:false,distinct:false,builtin:false },column.position)
    }

    fn insert_places(&mut self, rows: Vec<Vec<Expr>>, list: &mut Vec<crate::ast::Ident>, places: &[Option<(String,Vec<Expr>)>])
        -> Result<InsertSource, SqlError> {
        let mut columns: Vec<crate::ast::Ident> = Vec::new();
        let mut slots = Vec::new();
        for (column,place) in list.iter().zip(places) {
            // Parts of one column make one value. A column given whole as well
            // stays in the list twice, which the engine refuses.
            let whole = list.iter().zip(places).any(|(c,p)| p.is_none() && c.name == column.name);
            let known = if whole { None } else { columns.iter().position(|c| c.name == column.name) };
            slots.push(known.unwrap_or(columns.len()));
            if known.is_none() { columns.push(column.clone()); }
        }
        let mut out = Vec::new();
        for row in rows {
            let mut values: Vec<Expr> = Vec::new();
            for (n,value) in row.into_iter().enumerate() {
                let Some(Some((name,args))) = places.get(n) else { values.push(value); continue; };
                if matches!(value.kind,ExprKind::Default) {
                    return Err(list.get(n).map_or_else(|| self.unexpected(),|c| no_default(name,c)));
                }
                let mut args = args.clone();
                let at = args.first().map_or(value.position,|a| a.position);
                let old = slots.get(n).and_then(|&i| values.get_mut(i));
                if let (Some(old),Some(base)) = (&old,args.first_mut()) { *base = (**old).clone(); }
                args.push(value);
                let new = self.node(ExprKind::Function { name: name.clone(),args,star: false,distinct: false,builtin: false },at)?;
                match old { Some(old) => *old = new, None => values.push(new) }
            }
            out.push(values);
        }
        *list = columns;
        Ok(InsertSource::Values(out))
    }

    pub(super) fn insert(&mut self) -> Result<Insert, SqlError> {
        self.bump();
        self.expect_kw("into")?;
        let table = self.qualified_name()?;
        let alias = if self.eat_kw("as") { Some(self.col_id()?.name) } else { None };
        let mut columns = None;
        let mut places: Vec<Option<(String,Vec<Expr>)>> = Vec::new();
        if self.is(&TokenKind::LParen) && !matches!(self.keyword_n(1), Some("select" | "with" | "values" | "table")) {
            let (list,found) = self.target_list(None)?;
            places = found;
            columns = Some(list);
        }
        let overriding = if self.eat_kw("overriding") {
            let system = self.eat_kw("system");
            if !system { self.expect_kw("user")?; }
            self.expect_kw("value")?;
            Some(system)
        } else { None };
        let source = if self.eat_kw("default") {
            self.expect_kw("values")?;
            InsertSource::DefaultValues
        } else if self.eat_kw("values") {
            let mut rows: Vec<Vec<Expr>> = Vec::new();
            loop {
                self.expect(&TokenKind::LParen)?;
                let mut row = Vec::new();
                loop {
                    row.push(self.value_or_default()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen)?;
                if let Some(first) = rows.first() {
                    if first.len() != row.len() {
                        let position = row.first().map_or(self.start(), |e| e.position);
                        return Err(SqlError::at(
                            codes::SYNTAX_ERROR,
                            String::from("VALUES lists must all be the same length"),
                            position,
                        ));
                    }
                }
                rows.push(row);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            InsertSource::Values(rows)
        } else if self.is_kw("select") || self.is_kw("with") || self.is_kw("table") || self.is(&TokenKind::LParen) {
            InsertSource::Select(Box::new(self.select()?))
        } else {
            return Err(self.unexpected());
        };
        let mut parts = Vec::new();
        let source = match (source,&mut columns) {
            (InsertSource::Values(rows),Some(list)) if places.iter().any(Option::is_some) => self.insert_places(rows,list,&places)?,
            (source,Some(list)) if places.iter().any(Option::is_some) => {
                for (column,place) in list.iter().zip(std::mem::take(&mut places)) {
                    parts.push(match place {
                        None => None,
                        Some((name,args)) => {
                            let name = match name.strip_prefix("#set") {
                                Some(axes) => format!("#put\0{}\0[{}",column.name,axes),
                                None => name,
                            };
                            Some(self.node(ExprKind::Function { name,args,star:false,distinct:false,builtin:false },column.position)?)
                        }
                    });
                }
                source
            }
            (source,_) => source,
        };
        let at = self.start();
        let conflict = if self.eat_kw("on") {
            self.expect_kw("conflict")?;
            let mut keys = Vec::new();
            let mut constraint = None;
            let mut predicate = None;
            if self.eat(&TokenKind::LParen) {
                loop {
                    keys.push(self.index_key()?);
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
                predicate = self.where_clause()?;
            }
            else if self.eat_kw("on") {
                self.expect_kw("constraint")?;
                constraint = Some(self.col_id()?);
            }
            self.expect_kw("do")?;
            let mut assignments = Vec::new();
            let mut filter = None;
            if !self.eat_kw("nothing") {
                self.expect_kw("update")?;
                if keys.is_empty() && constraint.is_none() {
                    return Err(SqlError::at("42601",
                        "ON CONFLICT DO UPDATE requires inference specification or constraint name".to_string(), at));
                }
                assignments = self.assignments(alias.as_ref().unwrap_or(&table.name))?;
                filter = self.where_clause()?;
            }
            Some(Conflict { predicate, columns: keys, constraint, assignments, filter })
        } else { None };
        Ok(Insert { places: parts, alias, conflict, overriding, returning: self.returning()?, handed: Vec::new(), table, columns, source, system_columns: self.system_columns })
    }

    pub(super) fn returning(&mut self) -> Result<Vec<SelectItem>, SqlError> {
        let mut items = Vec::new();
        if self.eat_kw("returning") {
            loop {
                items.push(self.target()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
        }
        Ok(items)
    }

    pub(super) fn update(&mut self) -> Result<Update, SqlError> {
        self.bump();
        let table = self.table_ref(true)?;
        let assignments = self.assignments(table.alias.as_ref().unwrap_or(&table.name.name))?;
        let from = self.dml_source("from")?;
        let filter = self.where_clause()?;
        Ok(Update { from, returning: self.returning()?, handed: Vec::new(), table, assignments, filter })
    }

    pub(super) fn dml_source(&mut self, keyword: &str) -> Result<Vec<FromItem>, SqlError> {
        let mut items = Vec::new();
        if self.eat_kw(keyword) {
            loop {
                items.push(self.from_item()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
        }
        Ok(items)
    }

    /// The `width` values of `SET (a, b) = ...`: a row or a sub-query.
    fn row_values(&mut self, width: usize) -> Result<Vec<Expr>, SqlError> {
        let at = self.start();
        let mut row = self.is_kw("row") && matches!(self.peek_n(1).kind,TokenKind::LParen);
        if row { self.bump(); }
        let nested = !row && (matches!(self.keyword_n(1),Some("select" | "with" | "values" | "table")) || matches!(self.peek_n(1).kind,TokenKind::LParen));
        let mut values = Vec::new();
        if self.is(&TokenKind::LParen) && !nested {
            self.bump();
            loop {
                values.push(self.value_or_default()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
            row = row || values.len() > 1;
        } else {
            let value = self.expr()?;
            match value.kind {
                ExprKind::Scalar(_) => {
                    for n in 0..width {
                        values.push(self.node(ExprKind::Function { name: format!("#item{}/{}",n,width),args: vec![value.clone()],
                            star: false,distinct: false,builtin: false },value.position)?);
                    }
                    return Ok(values);
                }
                ExprKind::Function { name,args,.. } if name == "row" => { values = args; row = true; }
                _ => values.push(value),
            }
        }
        if !row {
            return Err(SqlError::at(codes::FEATURE_NOT_SUPPORTED,"source for a multiple-column UPDATE item must be a sub-SELECT or ROW() expression".to_string(),
                values.first().map_or(at,|v| v.position)));
        }
        if values.len() != width {
            return Err(SqlError::at(codes::SYNTAX_ERROR,"number of columns does not match number of values".to_string(),at));
        }
        Ok(values)
    }

    pub(super) fn assignments(&mut self, target_name: &str) -> Result<Vec<Assignment>, SqlError> {
        self.expect_kw("set")?;
        let mut assignments = Vec::new();
        loop {
            if self.is(&TokenKind::LParen) {
                let (columns,places) = self.target_list(Some(target_name))?;
                if !self.is_op("=") { return Err(self.unexpected()); }
                self.bump();
                let values = self.row_values(columns.len())?;
                for ((column,place),value) in columns.into_iter().zip(places).zip(values) {
                    let value = self.placed(&column,place,value)?;
                    assignments.push(Assignment { column,value });
                }
                if self.eat(&TokenKind::Comma) { continue; }
                break;
            }
            let column = self.col_id()?;
            let place = self.place(&column,Some(target_name))?;
            if !self.is_op("=") {
                return Err(self.unexpected());
            }
            self.bump();
            let value = self.value_or_default()?;
            let value = self.placed(&column,place,value)?;
            assignments.push(Assignment { column, value });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        Ok(assignments)
    }

    pub(super) fn where_clause(&mut self) -> Result<Option<Expr>, SqlError> {
        if !self.is_kw("where") {
            return Ok(None);
        }
        self.bump();
        // The engine knows the column of this made-up table as the cursor.
        if self.is_kw("current") && self.is_kw_n(1, "of") {
            self.bump();
            self.bump();
            let position = self.start();
            let name = self.col_id()?.name;
            return Ok(Some(self.node(ExprKind::Column { table: Some("\0current of".to_string()), name }, position)?));
        }
        Ok(Some(self.expr()?))
    }

    pub(super) fn delete(&mut self) -> Result<Delete, SqlError> {
        self.bump();
        self.expect_kw("from")?;
        let table = self.table_ref(true)?;
        let from = self.dml_source("using")?;
        let filter = self.where_clause()?;
        Ok(Delete { from, returning: self.returning()?, handed: Vec::new(), table, filter })
    }

    /// `MERGE INTO [ONLY] target USING source ON condition WHEN ... [RETURNING]`.
    pub(super) fn merge(&mut self) -> Result<Merge, SqlError> {
        self.bump();
        self.expect_kw("into")?;
        let only = self.eat_kw("only");
        let at = self.start();
        let name = self.qualified_name()?;
        if self.is_op("*") { self.bump(); }
        let alias = if self.eat_kw("as") { Some(self.col_id()?.name) }
            else if matches!(self.peek().kind, TokenKind::Word { .. }) && !self.is_kw("using") { Some(self.col_id()?.name) }
            else { None };
        let table = TableRef { sample: None, column_types:Vec::new(), item_columns: Vec::new(), lateral: false, rows_from: Vec::new(), function: None, derived: None, nested: None,
            name: QualifiedName { position: at, ..name }, alias, columns: Vec::new(), system_columns: self.system_columns, known: Vec::new(), only };
        self.expect_kw("using")?;
        let from = vec![self.from_item()?];
        self.expect_kw("on")?;
        let on = self.expr()?;
        let target = table.alias.clone().unwrap_or_else(|| table.name.name.clone());
        let mut clauses = vec![self.merge_when(&target)?];
        while self.is_kw("when") { clauses.push(self.merge_when(&target)?); }
        Ok(Merge { table, from, on, clauses, returning: self.returning()? })
    }

    fn merge_when(&mut self, target: &str) -> Result<MergeWhen, SqlError> {
        self.expect_kw("when")?;
        let matched = if self.eat_kw("matched") {
            MergeMatch::Matched
        } else {
            self.expect_kw("not")?;
            self.expect_kw("matched")?;
            if !self.eat_kw("by") { MergeMatch::NotMatchedByTarget }
            else if self.eat_kw("source") { MergeMatch::NotMatchedBySource }
            else { self.expect_kw("target")?; MergeMatch::NotMatchedByTarget }
        };
        let condition = if self.eat_kw("and") { Some(self.expr()?) } else { None };
        self.expect_kw("then")?;
        let inserts = matched == MergeMatch::NotMatchedByTarget;
        let action = if self.eat_kw("do") {
            self.expect_kw("nothing")?;
            MergeAction::Nothing
        } else if inserts && self.eat_kw("insert") {
            self.merge_insert()?
        } else if !inserts && self.eat_kw("delete") {
            MergeAction::Delete
        } else if !inserts && self.eat_kw("update") {
            // Array element assignments name the target as the command does.
            MergeAction::Update(self.assignments(target)?)
        } else {
            return Err(self.unexpected());
        };
        Ok(MergeWhen { matched, condition, action })
    }

    fn merge_insert(&mut self) -> Result<MergeAction, SqlError> {
        let (mut columns,places) = if self.is(&TokenKind::LParen) {
            let (list,places) = self.target_list(None)?;
            (Some(list),places)
        } else { (None,Vec::new()) };
        let overriding = if self.eat_kw("overriding") {
            let system = self.eat_kw("system");
            if !system { self.expect_kw("user")?; }
            self.expect_kw("value")?;
            Some(system)
        } else { None };
        if columns.is_none() && overriding.is_none() && self.eat_kw("default") {
            self.expect_kw("values")?;
            return Ok(MergeAction::Insert { columns, overriding, values: None });
        }
        self.expect_kw("values")?;
        self.expect(&TokenKind::LParen)?;
        let mut values = vec![self.value_or_default()?];
        while self.eat(&TokenKind::Comma) { values.push(self.value_or_default()?); }
        self.expect(&TokenKind::RParen)?;
        if let Some(list) = columns.as_mut().filter(|_| places.iter().any(Option::is_some)) {
            if let InsertSource::Values(rows) = self.insert_places(vec![std::mem::take(&mut values)],list,&places)? {
                values = rows.into_iter().next().unwrap_or_default();
            }
        }
        Ok(MergeAction::Insert { columns, overriding, values: Some(values) })
    }
}
