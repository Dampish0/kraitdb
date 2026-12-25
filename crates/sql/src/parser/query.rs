//! SELECT: targets, FROM, grouping, set operations, WITH and ORDER BY.

use super::*;

impl<'a> Parser<'a> {
    pub(super) fn at_targets_end(&self) -> bool {
        match &self.peek().kind {
            TokenKind::Semicolon | TokenKind::Eof | TokenKind::RParen => true,
            TokenKind::Word { text, quoted: false } => matches!(
                text.as_str(),
                "from" | "where" | "group" | "having" | "order" | "limit" | "offset" | "fetch" | "into" | "union"
                    | "intersect" | "except" | "window" | "for"
            ),
            _ => false,
        }
    }

    pub(super) fn target(&mut self) -> Result<SelectItem, SqlError> {
        let position = self.start();
        if self.is_op("*") {
            self.bump();
            return Ok(SelectItem::Wildcard { position });
        }
        if let TokenKind::Word { text, quoted } = self.peek().kind.clone() {
            // `t.*`, `schema.t.*`, ...: qualifier parts joined by NUL.
            let mut n = 1;
            while self.peek_n(n).kind == TokenKind::Dot && matches!(self.peek_n(n.saturating_add(1)).kind, TokenKind::Word { .. }) {
                n = n.saturating_add(2);
            }
            let wildcard = self.peek_n(n).kind == TokenKind::Dot
                && self.peek_n(n.saturating_add(1)).kind == TokenKind::Op(String::from("*"));
            let after = self.peek_n(n.saturating_add(2)).kind.clone();
            let continued = match &after {
                TokenKind::Op(_) | TokenKind::DoubleColon | TokenKind::LBracket => true,
                TokenKind::Word { text, quoted: false } => matches!(text.as_str(), "is" | "isnull" | "notnull"),
                _ => false,
            };
            if wildcard && !continued && (quoted || !is_reserved(&text)) {
                let mut parts = Vec::new();
                for _ in 0..n.saturating_add(2) {
                    if let TokenKind::Word { text, .. } = self.bump().kind { parts.push(text); }
                }
                return Ok(SelectItem::TableWildcard { table: parts.join("\0"), position });
            }
        }
        let expr = self.expr()?;
        let alias = if self.eat_kw("as") {
            Some(self.label()?)
        } else {
            match self.peek().kind.clone() {
                TokenKind::Word { text, quoted } if quoted || !is_bare_label_excluded(&text) => {
                    self.bump();
                    Some(text)
                }
                _ => None,
            }
        };
        Ok(SelectItem::Expr { expr, alias })
    }

    /// A table in `FROM`, `UPDATE` or `DELETE`, with an optional alias. In `UPDATE` and
    /// `DELETE` a bare alias can't be `set`, which would start the next clause.
    pub(super) fn table_ref(&mut self, dml: bool) -> Result<TableRef, SqlError> {
        let lateral = !dml && self.eat_kw("lateral");
        let rows = !dml && self.is_kw("rows") && self.is_kw_n(1,"from");
        let mut rows_from = Vec::new();
        let mut item_columns = Vec::new();
        if rows { self.bump(); self.bump(); self.expect(&TokenKind::LParen)?; }
        let position = self.start();
        let derived = if !dml && self.eat(&TokenKind::LParen) { Some(self.subquery()?) } else { None };
        // The functions written without parentheses, as PostgreSQL takes in FROM.
        let bare = !dml && derived.is_none() && matches!(self.keyword(), Some("current_date" | "current_time" | "current_timestamp"
            | "localtime" | "localtimestamp" | "current_user" | "session_user" | "user" | "current_role" | "current_catalog"
            | "current_schema"));
        let only = derived.is_none() && self.eat_kw("only");
        let enclosed = only && self.eat(&TokenKind::LParen);
        let mut called = None;
        let name = if derived.is_some() {
            QualifiedName { schema: None, name: String::new(), position }
        } else if bare {
            let call = self.primary()?;
            let name = match &call.kind { ExprKind::Function { name, .. } => name.clone(), _ => return Err(self.unexpected()) };
            called = Some(call);
            QualifiedName { schema: None, name, position }
        } else {
            self.qualified_name()?
        };
        if enclosed { self.expect(&TokenKind::RParen)?; }
        if derived.is_none() && !only && self.is_op("*") { self.bump(); }
        let function = if let Some(call) = called {
            let ord = self.eat_kw("with");
            if ord { self.expect_kw("ordinality")?; }
            Some((call, ord))
        } else if !dml && !only && derived.is_none() && self.is(&TokenKind::LParen) {
            let mut call = self.function_call(match &name.schema {
                Some(s) if s != "pg_catalog" => format!("{}\0{}",s,name.name),
                _ => name.name.clone(),
            }, position)?;
            if name.schema.as_deref() == Some("pg_catalog") { super::expr::written_builtin(&mut call); }
            if rows {
                item_columns.push(self.item_definitions()?);
                while self.eat(&TokenKind::Comma) {
                    let f = self.qualified_name()?;
                    rows_from.push(self.function_call(match &f.schema {
                        Some(s) if s != "pg_catalog" => format!("{}\0{}",s,f.name),
                        _ => f.name,
                    },f.position)?);
                    item_columns.push(self.item_definitions()?);
                }
                self.expect(&TokenKind::RParen)?;
            }
            let ord = self.eat_kw("with");
            if ord { self.expect_kw("ordinality")?; }
            Some((call, ord))
        } else { None };
        // `f() AS (a int)` names no alias.
        let unnamed = function.is_some() && self.is_kw("as") && self.peek_n(1).kind == TokenKind::LParen;
        if unnamed { self.bump(); }
        let alias = if unnamed { None } else { self.table_alias(dml)? };
        let mut column_types = Vec::new();
        let columns = if unnamed {
            self.column_definitions(&mut column_types)?
        } else if !dml && alias.is_some() && self.is(&TokenKind::LParen) {
            if function.is_some() && self.typed_columns() {
                self.column_definitions(&mut column_types)?
            } else {
                self.name_list()?
            }
        } else {
            Vec::new()
        };
        if (lateral && derived.is_none() || rows) && function.is_none() { return Err(unsupported("LATERAL", position)); }
        let sample = if !dml && derived.is_none() && function.is_none() && self.eat_kw("tablesample") {
            Some(Box::new(self.sample()?))
        } else { None };
        if item_columns.iter().all(Vec::is_empty) { item_columns.clear(); }
        Ok(TableRef { sample, lateral, rows_from, item_columns, name, alias, columns, column_types, derived, function, system_columns: self.system_columns, known: Vec::new(), only, nested: None })
    }

    /// What follows `TABLESAMPLE`.
    fn sample(&mut self) -> Result<Sample, SqlError> {
        let method = self.qualified_name()?;
        self.expect(&TokenKind::LParen)?;
        let mut args = Vec::new();
        loop {
            args.push(self.expr()?);
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        let repeatable = if self.eat_kw("repeatable") {
            self.expect(&TokenKind::LParen)?;
            let seed = self.expr()?;
            self.expect(&TokenKind::RParen)?;
            Some(seed)
        } else { None };
        Ok(Sample { method, args, repeatable })
    }

    fn table_alias(&mut self, dml: bool) -> Result<Option<String>, SqlError> {
        if self.eat_kw("as") { return Ok(Some(self.col_id()?.name)); }
        Ok(match self.peek().kind.clone() {
            TokenKind::Word { text, quoted }
                if quoted || !(is_reserved(&text) || is_type_func_keyword(&text) || (dml && text == "set")) =>
            {
                self.bump();
                Some(text)
            }
            _ => None,
        })
    }

    /// The `AS (a int, ...)` of one function inside `ROWS FROM(...)`.
    fn item_definitions(&mut self) -> Result<Vec<(Ident, TypeName)>, SqlError> {
        if !self.eat_kw("as") { return Ok(Vec::new()); }
        let mut types = Vec::new();
        let names = self.column_definitions(&mut types)?;
        Ok(names.into_iter().zip(types).collect())
    }

    /// Whether the list at `(` gives types: `(a int, ...)` rather than `(a, ...)`.
    fn typed_columns(&mut self) -> bool {
        matches!(self.peek_n(1).kind, TokenKind::Word { .. })
            && !matches!(self.peek_n(2).kind, TokenKind::Comma | TokenKind::RParen)
    }

    fn column_definitions(&mut self, types: &mut Vec<TypeName>) -> Result<Vec<Ident>, SqlError> {
        self.expect(&TokenKind::LParen)?;
        let mut names = Vec::new();
        loop {
            names.push(self.col_id()?);
            types.push(self.type_name()?);
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(names)
    }

    pub(super) fn from_item(&mut self) -> Result<FromItem, SqlError> {
        let mut item = self.join_operand()?;
        self.joins(&mut item)?;
        Ok(item)
    }

    fn at_join(&self) -> bool {
        matches!(self.keyword(), Some("join" | "natural" | "cross" | "inner" | "left" | "right" | "full"))
    }

    /// Whether the parenthesis here opens a joined table and not a query.
    fn at_joined_table(&self) -> bool {
        let mut leading = 0usize;
        while self.peek_n(leading).kind == TokenKind::LParen { leading = leading.saturating_add(1); }
        if leading == 0 { return false; }
        let word = |n: usize, words: &[&str]| matches!(&self.peek_n(n).kind,
            TokenKind::Word { text, quoted: false } if words.contains(&text.as_str()));
        if !word(leading, &["select","with","values","table"]) { return true; }
        // A query is in the innermost one. What follows its end says whether
        // the next one out holds a longer query or a table made of it.
        let mut open = leading;
        let mut at = leading;
        loop {
            let next = at.saturating_add(1);
            match self.peek_n(at).kind {
                TokenKind::LParen => open = open.saturating_add(1),
                TokenKind::RParen => {
                    open = open.saturating_sub(1);
                    if open == 0 { return false; }
                    if open < leading && self.peek_n(next).kind != TokenKind::RParen &&
                        !word(next, &["union","intersect","except","order","limit","offset","fetch","for"]) { return true; }
                }
                TokenKind::Eof => return false,
                _ => {}
            }
            at = next;
        }
    }

    /// A table, or a joined table in parentheses. The joins of the latter
    /// stay as they are when more joins follow, since those bind to the left.
    fn join_operand(&mut self) -> Result<FromItem, SqlError> {
        if !self.at_joined_table() { return Ok(FromItem { first: self.table_ref(false)?, joins: Vec::new() }); }
        let position = self.start();
        self.bump();
        self.enter()?;
        let inner = self.at_joined_table();
        let item = self.from_item()?;
        self.leave();
        if item.joins.is_empty() && !inner { return Err(self.unexpected()); }
        self.expect(&TokenKind::RParen)?;
        let Some(alias) = self.table_alias(false)? else { return Ok(item); };
        let columns = if self.is(&TokenKind::LParen) { self.name_list()? } else { Vec::new() };
        // Only the alias can be named from outside, as for a subquery.
        let query = Select { items: vec![SelectItem::Wildcard { position }], from: vec![item], ..Select::default() };
        Ok(FromItem { first: TableRef { derived: Some(Box::new(query)), alias: Some(alias), columns, ..Self::unnamed(position) }, joins: Vec::new() })
    }

    fn unnamed(position: usize) -> TableRef {
        TableRef { sample: None, lateral: false, rows_from: Vec::new(), function: None, derived: None, name: QualifiedName { schema: None, name: String::new(), position },
            alias: None, columns: Vec::new(), column_types: Vec::new(), item_columns: Vec::new(), system_columns: 0, known: Vec::new(), only: false, nested: None }
    }

    fn joins(&mut self, item: &mut FromItem) -> Result<(), SqlError> {
        while self.at_join() {
            let natural = self.eat_kw("natural");
            let cross = !natural && self.eat_kw("cross");
            let kind = if cross {
                JoinKind::Inner
            } else if self.eat_kw("left") {
                JoinKind::Left
            } else if self.eat_kw("right") {
                JoinKind::Right
            } else if self.eat_kw("full") {
                JoinKind::Full
            } else {
                self.eat_kw("inner");
                JoinKind::Inner
            };
            if kind != JoinKind::Inner { self.eat_kw("outer"); }
            self.expect_kw("join")?;
            let position = self.start();
            let mut right = self.join_operand()?;
            // `a JOIN b JOIN c ON p ON q`: the joins before the condition are the operand's.
            if !natural && !cross && self.at_join() {
                self.enter()?;
                self.joins(&mut right)?;
                self.leave();
            }
            let table = if right.joins.is_empty() { right.first } else {
                TableRef { nested: Some(Box::new(right)), ..Self::unnamed(position) }
            };
            let condition = if natural {
                JoinCondition::Natural
            } else if cross {
                JoinCondition::Cross
            } else if self.eat_kw("using") {
                JoinCondition::Using(self.name_list()?)
            } else {
                self.expect_kw("on")?;
                JoinCondition::On(self.expr()?)
            };
            item.joins.push(Join { kind, table, condition });
        }
        Ok(())
    }

    pub(super) fn query_start(&self) -> bool {
        matches!(self.keyword(), Some("select" | "with" | "values" | "table"))
    }

    /// Whether the parenthesis at the cursor opens a query rather than an
    /// expression: `((SELECT ..) UNION ..)`, or a query only parenthesised.
    /// `Some(true)` if a set operation or a query clause follows one of
    /// them. Looks ahead over at most 64 parentheses.
    pub(super) fn parenthesised_query(&self) -> Option<bool> {
        let parens = (0..=64).take_while(|&n| self.peek_n(n).kind == TokenKind::LParen).count();
        if parens == 0 || parens > 64 || !matches!(self.keyword_n(parens), Some("select" | "with" | "values" | "table")) {
            return None;
        }
        for level in 0..parens {
            let mut open = 0usize;
            let mut at = level;
            loop {
                match self.peek_n(at).kind {
                    TokenKind::LParen => open = open.saturating_add(1),
                    TokenKind::RParen => { open = open.saturating_sub(1); if open == 0 { break; } }
                    _ => {}
                }
                at = at.saturating_add(1);
                if self.pos.saturating_add(at) >= self.tokens.len() { return None; }
            }
            let after = at.saturating_add(1);
            if matches!(self.keyword_n(after), Some("union" | "intersect" | "except" | "order" | "limit" | "offset" | "fetch" | "for")) {
                return Some(true);
            }
            if self.peek_n(after).kind != TokenKind::RParen { return None; }
        }
        Some(false)
    }

    /// The caller consumed '('. Keep query recursion bounded independently
    /// of expression recursion, including subqueries in FROM.
    pub(super) fn subquery(&mut self) -> Result<Box<Select>, SqlError> {
        if !self.query_start() && !self.is(&TokenKind::LParen) { return Err(unsupported("non-SELECT subqueries", self.start())); }
        let q = self.nested_select()?;
        self.expect(&TokenKind::RParen)?;
        Ok(Box::new(q))
    }

    /// A query inside another one.
    pub(super) fn nested_select(&mut self) -> Result<Select, SqlError> {
        let at = self.start();
        if self.query_depth >= MAX_QUERIES { return Err(too_deep(at)); }
        // Counted apart from `depth`, which the expression around it uses.
        self.query_depth += 1;
        let (tallest, below) = (self.tallest.replace(0), std::mem::take(&mut self.below));
        let q = self.select()?;
        let total = self.tallest.replace(tallest).saturating_add(self.below).saturating_add(1);
        if total > MAX_TOTAL { return Err(too_deep(at)); }
        self.below = below.max(total);
        self.query_depth -= 1;
        Ok(q)
    }

    pub(super) fn branch(&mut self) -> Result<Select, SqlError> {
        if self.eat(&TokenKind::LParen) {
            // Parentheses around a branch of the statement's own query make no
            // subquery of it, where `INTO` goes.
            let own = usize::from(self.query_depth == self.grouped);
            self.grouped += own;
            let inner = self.subquery();
            self.grouped -= own;
            return Ok(*inner?);
        }
        if self.eat_kw("values") {
            // Small inline tables share UNION ALL's column coercions.
            let mut rows = Vec::new();
            loop {
                self.expect(&TokenKind::LParen)?;
                let mut row = Select::default();
                loop {
                    let alias = Some(format!("column{}", row.items.len().saturating_add(1)));
                    let expr = self.expr()?;
                    // `t.*` is each column of `t`, as in a select list.
                    row.items.push(match expr.kind {
                        ExprKind::Column { table: Some(table), name } if name == crate::WHOLE_ROW =>
                            SelectItem::TableWildcard { table, position: expr.position },
                        _ => SelectItem::Expr { expr, alias },
                    });
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
                rows.push(row);
                if !self.eat(&TokenKind::Comma) { break; }
            }
            let mut rows = rows.into_iter();
            let left = rows.next().ok_or_else(|| self.unexpected())?;
            return Ok(match rows.next() {
                None => left,
                Some(right) => {
                    let set = Compound { op: SetOp::Union, all: true, left, right, rows: Some(rows.collect()), height: 1 };
                    Select { set: Some(Box::new(set)), ..Select::default() }
                }
            });
        }
        if self.is_kw("table") {
            // `TABLE t` is short for `SELECT * FROM t`.
            // Nothing in the text stands for the columns.
            let position = usize::MAX;
            self.bump();
            let only = self.eat_kw("only");
            let name = self.qualified_name()?;
            if !only && self.is_op("*") { self.bump(); }
            return Ok(Select {
                items: vec![SelectItem::Wildcard { position }],
                from: vec![FromItem {
                    first: TableRef { sample: None, column_types:Vec::new(), item_columns: Vec::new(), lateral: false, rows_from: Vec::new(), function: None, name, derived: None, alias: None,
                        columns: Vec::new(), system_columns: self.system_columns, known: Vec::new(), only, nested: None },
                    joins: Vec::new(),
                }],
                ..Select::default()
            });
        }
        self.expect_kw("select")?;
        if self.query_depth == self.grouped { self.branches = self.branches.saturating_add(1); }
        let distinct = if self.eat_kw("distinct") {
            let mut keys = Vec::new();
            if self.eat_kw("on") {
                self.expect(&TokenKind::LParen)?;
                keys.push(self.expr()?);
                while self.eat(&TokenKind::Comma) { keys.push(self.expr()?); }
                self.expect(&TokenKind::RParen)?;
            }
            if self.at_targets_end() { return Err(self.unexpected()); }
            Some(keys)
        } else {
            self.eat_kw("all");
            None
        };
        let mut items = Vec::new();
        if !self.at_targets_end() {
            loop {
                items.push(self.target()?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        if self.eat_kw("into") { self.into_target()?; }
        let mut from = Vec::new();
        if self.eat_kw("from") {
            from.push(self.from_item()?);
            while self.eat(&TokenKind::Comma) { from.push(self.from_item()?); }
        }
        let filter = if self.eat_kw("where") { Some(self.expr()?) } else { None };
        let mut group_by = Vec::new();
        let mut group_distinct = false;
        let mut sets = Vec::new();
        let mut grouping = Vec::new();
        if self.eat_kw("group") {
            self.expect_kw("by")?;
            group_distinct = self.eat_kw("distinct");
            if !group_distinct { self.eat_kw("all"); }
            sets = self.group_list(&mut group_by, "product", 0, &mut grouping)?;
            if grouping.iter().all(|g| matches!(g, Grouping::Keys(k) if !k.is_empty())) { grouping.clear(); }
        }
        let having = if self.eat_kw("having") { Some(self.expr()?) } else { None };
        let mut windows = Vec::new();
        if self.eat_kw("window") {
            loop {
                let name = self.col_id()?;
                self.expect_kw("as")?;
                windows.push((name,self.window()?));
                if !self.eat(&TokenKind::Comma) { break; }
            }
        }
        Ok(Select { distinct, items, from, filter, group_by, group_distinct, sets, grouping, having, windows, ..Select::default() })
    }

    /// The target of `SELECT .. INTO`, kept aside until the statement is
    /// whole: only the first branch of a statement's own query may have it.
    fn into_target(&mut self) -> Result<(), SqlError> {
        let named = |p: &Self| matches!(p.peek_n(1).kind, TokenKind::Word { .. });
        let temporary = matches!(self.keyword(), Some("temp" | "temporary")) && named(self);
        if temporary { self.bump(); }
        let unlogged = !temporary && self.is_kw("unlogged") && named(self);
        if unlogged { self.bump(); }
        self.eat_kw("table");
        let name = self.qualified_name()?;
        if self.query_depth > self.grouped { return Err(into_refused(name.position)); }
        if self.branches > 1 {
            return Err(SqlError::at(codes::SYNTAX_ERROR,
                String::from("INTO is only allowed on first SELECT of UNION/INTERSECT/EXCEPT"), name.position));
        }
        self.into = Some(IntoTarget { name, temporary, unlogged });
        Ok(())
    }

    /// Expand alternatives as lists of key indexes. Cap both the number
    /// and width before taking a Cartesian product.
    pub(super) fn group_list(&mut self, keys: &mut Vec<Expr>, mode: &str, depth: usize, shape: &mut Vec<Grouping>) -> Result<Vec<Vec<usize>>,SqlError> {
        if depth > 16 { return Err(too_deep(self.start())); }
        let mut out = if mode == "sets" { Vec::new() } else { vec![Vec::new()] };
        let mut prefix = Vec::new();
        loop {
            let nested = if self.is_kw("grouping") && self.is_kw_n(1,"sets") {
                self.bump(); self.bump(); Some("sets")
            } else if matches!(self.keyword(),Some("rollup"|"cube")) && self.peek_n(1).kind == TokenKind::LParen {
                if self.eat_kw("cube") { Some("cube") } else { self.bump(); Some("rollup") }
            } else { None };
            let mut next = if let Some(kind) = nested {
                self.expect(&TokenKind::LParen)?;
                let mut inner = Vec::new();
                let v = if self.is(&TokenKind::RParen) { vec![Vec::new()] }
                    else { self.group_list(keys,kind,depth + 1,&mut inner)? };
                shape.push(Grouping::Nested(kind,inner));
                self.expect(&TokenKind::RParen)?;
                v
            } else if self.is(&TokenKind::LParen) && self.peek_n(1).kind == TokenKind::RParen {
                self.bump(); self.bump();
                shape.push(Grouping::Keys(Vec::new()));
                vec![Vec::new()]
            } else {
                // `(a, b)` is a list of keys; `(a + b) / 2` is one.
                let mut set = Vec::new();
                let mut stack = vec![self.expr()?];
                while let Some(mut e) = stack.pop() {
                    if !matches!(&e.kind, ExprKind::Function { name, .. } if name == "row") || !self.opens(e.position) {
                        if keys.len() >= 512 { return Err(too_deep(self.start())); }
                        set.push(keys.len());
                        keys.push(e);
                    } else if let ExprKind::Function { args, .. } = &mut e.kind {
                        stack.extend(std::mem::take(args).into_iter().rev());
                    }
                }
                shape.push(Grouping::Keys(set.clone()));
                vec![set]
            };
            match mode {
                "sets" => out.extend(next),
                "rollup" => {
                    if next.len() != 1 { return Err(self.unexpected()); }
                    prefix.extend(next.pop().unwrap_or_default());
                    out.push(prefix.clone());
                }
                _ => {
                    if mode == "cube" { next.push(Vec::new()); }
                    if out.len().saturating_mul(next.len()) > 4096 { return Err(too_deep(self.start())); }
                    let mut product = Vec::new();
                    for a in out {
                        for b in &next {
                            let mut v = a.clone();
                            v.extend_from_slice(b);
                            product.push(v);
                        }
                    }
                    out = product;
                }
            }
            if out.len() > 4096 { return Err(too_deep(self.start())); }
            if !self.eat(&TokenKind::Comma) { break; }
        }
        if mode == "rollup" { out.reverse(); }
        Ok(out)
    }

    /// Whether a parenthesis starts at `position`.
    fn opens(&self, position: usize) -> bool {
        self.tokens.binary_search_by_key(&position, |t| t.start).ok()
            .and_then(|i| self.tokens.get(i)).map_or(false, |t| t.kind == TokenKind::LParen)
    }

    /// The upper tier consumes only INTERSECT. Each tier folds to the left.
    pub(super) fn set_expr(&mut self, upper: bool) -> Result<Select, SqlError> {
        let mut left = if upper { self.branch()? } else { self.set_expr(true)? };
        loop {
            let op = match self.keyword() {
                Some("union") if !upper => SetOp::Union,
                Some("except") if !upper => SetOp::Except,
                Some("intersect") if upper => SetOp::Intersect,
                _ => break,
            };
            let at = self.bump().start;
            let all = self.eat_kw("all");
            if !all { self.eat_kw("distinct"); }
            let right = if upper { self.branch()? } else { self.set_expr(true)? };
            let height = left.set.as_ref().map_or(0, |s| s.height)
                .max(right.set.as_ref().map_or(0, |s| s.height)).saturating_add(1);
            if height > MAX_CHAIN { return Err(too_deep(at)); }
            let set = Some(Box::new(Compound { op, all, left, right, rows: None, height }));
            left = Select { set, ..Select::default() };
        }
        Ok(left)
    }

    pub(super) fn order_list(&mut self) -> Result<Vec<OrderItem>,SqlError> {
        let mut order_by = Vec::new();
        if self.eat_kw("order") {
            self.expect_kw("by")?;
            loop {
                let expr = self.expr()?;
                let descending = if self.eat_kw("desc") {
                    true
                } else {
                    self.eat_kw("asc");
                    false
                };
                if self.is_kw("using") {
                    return Err(unsupported("ORDER BY ... USING", self.start()));
                }
                let nulls_first = if self.eat_kw("nulls") {
                    if self.eat_kw("first") {
                        Some(true)
                    } else {
                        self.expect_kw("last")?;
                        Some(false)
                    }
                } else {
                    None
                };
                order_by.push(OrderItem { expr, descending, nulls_first });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        Ok(order_by)
    }

    pub(super) fn cte_keys(&mut self) -> Result<Vec<Ident>, SqlError> {
        let mut keys = vec![self.col_id()?];
        while self.eat(&TokenKind::Comma) { keys.push(self.col_id()?); }
        self.expect_kw("set")?;
        Ok(keys)
    }

    pub(super) fn select(&mut self) -> Result<Select, SqlError> {
        let ctes = self.with_list(false)?;
        self.select_tail(ctes)
    }

    pub(super) fn with_list(&mut self,top:bool) -> Result<Vec<Cte>,SqlError> {
        let mut ctes = Vec::new();
        if self.eat_kw("with") {
            let recursive = self.eat_kw("recursive");
            loop {
                // A long dependency chain can recurse even without nested parentheses.
                if self.cte_count >= 32 { return Err(too_deep(self.start())); }
                self.cte_count += 1;
                let name = self.col_id()?;
                let columns = if self.is(&TokenKind::LParen) { self.name_list()? } else { Vec::new() };
                self.expect_kw("as")?;
                let materialized = if self.eat_kw("not") { self.expect_kw("materialized")?; Some(false) }
                    else if self.eat_kw("materialized") { Some(true) } else { None };
                self.expect(&TokenKind::LParen)?;
                let mut change = None;
                let query = if matches!(self.keyword(),Some("insert"|"update"|"delete"|"merge")) {
                    if !top { return Err(SqlError::at("0A000","WITH clause containing a data-modifying statement must be at the top level".to_string(),name.position)); }
                    change = Some(Box::new(self.statement()?));
                    self.expect(&TokenKind::RParen)?;
                    Box::new(Select::default())
                } else { self.subquery()? };
                let search = if self.eat_kw("search") {
                    let breadth = self.eat_kw("breadth");
                    if !breadth { self.expect_kw("depth")?; }
                    self.expect_kw("first")?;
                    self.expect_kw("by")?;
                    let keys = self.cte_keys()?;
                    Some(Search { breadth, keys, column: self.col_id()? })
                } else { None };
                let cycle = if self.eat_kw("cycle") {
                    let keys = self.cte_keys()?;
                    let mark = self.col_id()?;
                    let values = if self.eat_kw("to") {
                        let yes = self.expr()?;
                        self.expect_kw("default")?;
                        Some((yes,self.expr()?))
                    } else { None };
                    self.expect_kw("using")?;
                    Some(Cycle { keys, mark, values, path: self.col_id()? })
                } else { None };
                ctes.push(Cte { change, name, columns, query, recursive, materialized, search, cycle });
                if !self.eat(&TokenKind::Comma) { break; }
            }
        }
        if top { self.branches = 0; }
        Ok(ctes)
    }

    pub(super) fn select_tail(&mut self,ctes:Vec<Cte>) -> Result<Select,SqlError> {
        let mut query = self.set_expr(false)?;
        if !ctes.is_empty() { query.ctes = ctes; }
        let order_by = self.order_list()?;
        let mut limit: Option<Option<Expr>> = None;
        let mut offset: Option<Expr> = None;
        loop {
            let position = self.start();
            if self.eat_kw("limit") {
                if limit.is_some() {
                    return Err(SqlError::at(codes::SYNTAX_ERROR, String::from("multiple LIMIT clauses not allowed"), position));
                }
                limit = Some(if self.eat_kw("all") { None } else { Some(self.expr()?) });
                if self.is(&TokenKind::Comma) {
                    return Err(SqlError::at(codes::SYNTAX_ERROR, String::from("LIMIT #,# syntax is not supported"), position));
                }
            } else if self.eat_kw("offset") {
                if offset.is_some() {
                    return Err(SqlError::at(codes::SYNTAX_ERROR, String::from("multiple OFFSET clauses not allowed"), position));
                }
                offset = Some(self.expr()?);
                if !self.eat_kw("rows") {
                    self.eat_kw("row");
                }
            } else if self.eat_kw("fetch") {
                if limit.is_some() {
                    return Err(SqlError::at(codes::SYNTAX_ERROR, String::from("multiple LIMIT clauses not allowed"), position));
                }
                if !self.eat_kw("first") {
                    self.expect_kw("next")?;
                }
                let count = if self.is_kw("row") || self.is_kw("rows") {
                    self.node(ExprKind::Number(String::from("1")), self.start())?
                } else {
                    self.unary()?
                };
                if !self.eat_kw("rows") {
                    self.expect_kw("row")?;
                }
                if self.eat_kw("with") {
                    self.expect_kw("ties")?;
                    if order_by.is_empty() {
                        return Err(SqlError::new("42601","WITH TIES cannot be specified without ORDER BY clause".to_string()));
                    }
                    query.with_ties = true;
                } else { self.expect_kw("only")?; }
                limit = Some(Some(count));
            } else if self.eat_kw("for") {
                let strength = if self.eat_kw("key") { self.expect_kw("share")?; 0 }
                    else if self.eat_kw("share") { 1 }
                    else if self.eat_kw("no") { self.expect_kw("key")?; self.expect_kw("update")?; 2 }
                    else { self.expect_kw("update")?; 3 };
                let mut targets = Vec::new();
                if self.eat_kw("of") {
                    loop {
                        let position = self.start();
                        targets.push(self.col_id()?);
                        if self.is(&TokenKind::Dot) {
                            let clause = match strength { 0 => "FOR KEY SHARE", 1 => "FOR SHARE", 2 => "FOR NO KEY UPDATE", _ => "FOR UPDATE" };
                            return Err(SqlError::at("42601",format!("{} must specify unqualified relation names",clause),position));
                        }
                        if !self.eat(&TokenKind::Comma) { break; }
                    }
                }
                let nowait = self.eat_kw("nowait");
                let skip = !nowait && self.eat_kw("skip");
                if skip { self.expect_kw("locked")?; }
                query.locks.push(RowLock { strength,targets,nowait,skip });
            } else {
                break;
            }
        }
        if query.with_ties && query.locks.iter().any(|l| l.skip) {
            return Err(SqlError::new("42601","SKIP LOCKED and WITH TIES options cannot be used together".to_string()));
        }
        if !order_by.is_empty() { query.order_by = order_by; }
        if let Some(l) = limit { query.limit = l; }
        if offset.is_some() { query.offset = offset; }
        Ok(query)
    }
}
