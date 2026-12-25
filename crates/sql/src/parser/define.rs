//! CREATE TABLE and its columns, constraints, keys and identities; indexes, domains, types and views.

use super::*;

impl<'a> Parser<'a> {
    pub(super) fn signed(&mut self) -> Result<i64, SqlError> {
        let neg = self.is_op("-");
        if neg || self.is_op("+") { self.bump(); }
        let TokenKind::Number(n) = self.peek().kind.clone() else { return Err(self.unexpected()); };
        self.bump();
        let value = if neg { format!("-{}", n) } else { n };
        value.parse().map_err(|_| SqlError::new("22003", format!("value \"{}\" is out of range for type bigint",value)))
    }

    pub(super) fn restart_value(&mut self) -> Result<Option<i64>, SqlError> {
        if self.eat_kw("with") || self.is_op("-") || self.is_op("+") || matches!(self.peek().kind, TokenKind::Number(_)) {
            return Ok(Some(self.signed()?));
        }
        Ok(None)
    }

    pub(super) fn sequence(&mut self, alter: bool) -> Result<Statement, SqlError> {
        self.bump();
        let missing_ok = self.eat_kw("if");
        if missing_ok {
            if !alter { self.expect_kw("not")?; }
            self.expect_kw("exists")?;
        }
        let name = self.qualified_name()?;
        if alter {
            let change = if self.eat_kw("owner") {
                self.expect_kw("to")?;
                Some(SequenceChange::Owner(self.label()?))
            } else if self.eat_kw("rename") {
                self.expect_kw("to")?;
                Some(SequenceChange::Alter(Alter::RenameRelation(self.col_id()?)))
            } else if self.eat_kw("set") {
                if self.eat_kw("schema") { Some(SequenceChange::Alter(Alter::SetSchema(self.col_id()?.name))) }
                else if self.eat_kw("logged") { Some(SequenceChange::Alter(Alter::Persistence(false))) }
                else if self.eat_kw("unlogged") { Some(SequenceChange::Alter(Alter::Persistence(true))) }
                else { return Err(self.unexpected()); }
            } else { None };
            if let Some(change) = change { return Ok(Statement::AlterSequence(name,change,missing_ok)); }
        }
        Ok(Statement::Sequence { name, alter, missing_ok, options: self.sequence_options()? })
    }

    pub(super) fn sequence_options(&mut self) -> Result<SequenceOptions, SqlError> {
        let mut o = SequenceOptions::default();
        loop {
            let at = self.start();
            let no = self.eat_kw("no");
            let duplicate = if self.eat_kw("minvalue") {
                o.min.replace(if no { None } else { Some(self.signed()?) }).is_some()
            } else if self.eat_kw("maxvalue") {
                o.max.replace(if no { None } else { Some(self.signed()?) }).is_some()
            } else if self.eat_kw("cycle") {
                o.cycle.replace(!no).is_some()
            } else if no { return Err(self.unexpected()); }
            else if self.eat_kw("as") { o.ty.replace(self.type_name()?.name).is_some() }
            else if self.eat_kw("start") {
                self.eat_kw("with");
                o.start.replace(self.signed()?).is_some()
            } else if self.eat_kw("increment") {
                self.eat_kw("by");
                o.increment.replace(self.signed()?).is_some()
            } else if self.eat_kw("restart") { o.restart.replace(self.restart_value()?).is_some() }
            else if self.eat_kw("cache") { o.cache.replace(self.signed()?).is_some() }
            else if self.eat_kw("sequence") {
                self.expect_kw("name")?;
                o.name.replace(self.qualified_name()?).is_some()
            }
            else if self.eat_kw("owned") {
                self.expect_kw("by")?;
                let owner = if self.eat_kw("none") { None } else {
                    let first = self.col_id()?;
                    self.expect(&TokenKind::Dot)?;
                    let second = self.col_id()?.name;
                    let (schema, name, col) = if self.eat(&TokenKind::Dot) {
                        (Some(first.name), second, self.col_id()?.name)
                    } else { (None, first.name, second) };
                    Some((QualifiedName { schema, name, position: first.position }, col))
                };
                o.owner.replace(owner).is_some()
            } else { break; };
            if duplicate { return Err(SqlError::at("42601", "conflicting or redundant options".to_string(), at)); }
        }
        Ok(o)
    }

    pub(super) fn generated(&mut self) -> Result<bool, SqlError> {
        self.expect_kw("generated")?;
        if self.eat_kw("always") { return Ok(true); }
        self.expect_kw("by")?;
        self.expect_kw("default")?;
        Ok(false)
    }

    pub(super) fn identity(&mut self) -> Result<(bool, SequenceOptions), SqlError> {
        let always = self.generated()?;
        self.expect_kw("as")?;
        if !self.eat_kw("identity") { return Err(unsupported("generated columns", self.start())); }
        let options = if self.eat(&TokenKind::LParen) {
            let opts = self.sequence_options()?;
            self.expect(&TokenKind::RParen)?;
            opts
        } else { SequenceOptions::default() };
        Ok((always, options))
    }

    pub(super) fn action(&mut self, delete: bool) -> Result<Action, SqlError> {
        if self.eat_kw("cascade") { return Ok(Action::Cascade); }
        if self.eat_kw("restrict") { return Ok(Action::Restrict); }
        if self.eat_kw("no") {
            self.expect_kw("action")?;
            return Ok(Action::NoAction);
        }
        self.expect_kw("set")?;
        let null = self.eat_kw("null");
        if !null { self.expect_kw("default")?; }
        let cols = if delete && self.is(&TokenKind::LParen) { self.name_list()? } else { Vec::new() };
        Ok(if null { Action::SetNull(cols) } else { Action::SetDefault(cols) })
    }

    pub(super) fn constraint(&mut self, name: Option<String>, column: Option<Ident>) -> Result<Constraint, SqlError> {
        if self.eat_kw("check") {
            self.expect(&TokenKind::LParen)?;
            let expr = self.expr()?;
            self.expect(&TokenKind::RParen)?;
            let alone = self.eat_kw("no");
            if alone { self.expect_kw("inherit")?; }
            return Ok(Constraint::Check(name, expr, alone));
        }
        let columns = if let Some(id) = column { vec![id] } else {
            self.expect_kw("foreign")?;
            self.expect_kw("key")?;
            self.name_list()?
        };
        self.expect_kw("references")?;
        let parent = self.qualified_name()?;
        let keys = if self.is(&TokenKind::LParen) { self.name_list()? } else { Vec::new() };
        let mut full = false;
        if self.eat_kw("match") {
            full = self.eat_kw("full");
            if !full { self.expect_kw("simple")?; }
        }
        let mut delete = Action::NoAction;
        let mut update = Action::NoAction;
        while self.eat_kw("on") {
            if self.eat_kw("delete") { delete = self.action(true)?; }
            else { self.expect_kw("update")?; update = self.action(false)?; }
        }
        let mode = self.timing()?;
        Ok(Constraint::Foreign { mode, name, columns, parent, keys, full, delete, update })
    }

    pub(super) fn enum_label(&mut self) -> Result<String,SqlError> {
        if let TokenKind::String(s) = self.peek().kind.clone() { self.bump(); Ok(s) }
        else { Err(self.unexpected()) }
    }

    pub(super) fn domain_action(&mut self, alter: bool) -> Result<DomainAction,SqlError> {
        if alter && self.eat_kw("drop") {
            if self.eat_kw("default") { return Ok(DomainAction::Default(None)); }
            if self.eat_kw("not") { self.expect_kw("null")?; return Ok(DomainAction::NotNull(false)); }
            self.expect_kw("constraint")?;
            let skip = self.eat_kw("if");
            if skip { self.expect_kw("exists")?; }
            return Ok(DomainAction::Drop(self.col_id()?.name,skip));
        }
        if alter && !self.eat_kw("set") { self.expect_kw("add")?; }
        if !alter && self.is_kw("collate") { return Ok(DomainAction::Collate(self.collate_clause()?)); }
        let name = if self.eat_kw("constraint") { Some(self.col_id()?.name) } else { None };
        if self.eat_kw("default") { return Ok(DomainAction::Default(Some(self.expr()?))); }
        if self.eat_kw("not") { self.expect_kw("null")?; return Ok(DomainAction::NotNull(true)); }
        if self.eat_kw("null") { return Ok(DomainAction::NotNull(false)); }
        self.expect_kw("check")?;
        self.expect(&TokenKind::LParen)?;
        let expr = self.expr()?;
        self.expect(&TokenKind::RParen)?;
        Ok(DomainAction::Check(name,expr))
    }

    /// `CASCADE` or `RESTRICT` after an attribute's change. It only matters
    /// to typed tables, which don't exist.
    /// An optional CASCADE or RESTRICT, and whether it was CASCADE.
    fn cascades(&mut self) -> bool {
        let cascade = self.eat_kw("cascade");
        if !cascade { self.eat_kw("restrict"); }
        cascade
    }

    /// `{ADD | DROP | ALTER} ATTRIBUTE ... [, ...]`, after the first verb.
    fn attribute_changes(&mut self, first: &str) -> Result<TypeAction, SqlError> {
        let mut verb = first.to_string();
        let mut changes = Vec::new();
        loop {
            self.expect_kw("attribute")?;
            changes.push(match verb.as_str() {
                "add" => {
                    let field = self.col_id()?.name;
                    let ty = self.type_name()?;
                    TypeAction::AddAttribute(field, ty, self.cascades())
                }
                "drop" => {
                    let skip = self.eat_kw("if");
                    if skip { self.expect_kw("exists")?; }
                    let field = self.col_id()?.name;
                    TypeAction::DropAttribute(field, skip, self.cascades())
                }
                _ => {
                    let field = self.col_id()?.name;
                    if self.eat_kw("set") { self.expect_kw("data")?; }
                    self.expect_kw("type")?;
                    let ty = self.type_name()?;
                    TypeAction::AlterAttribute(field, ty, self.cascades())
                }
            });
            if !self.eat(&TokenKind::Comma) { break; }
            verb = if self.eat_kw("add") { "add" } else if self.eat_kw("drop") { "drop" } else {
                self.expect_kw("alter")?;
                "alter"
            }.to_string();
        }
        if changes.len() == 1 {
            return changes.pop().ok_or_else(|| self.unexpected());
        }
        // PostgreSQL drops first, then changes types, then adds.
        changes.sort_by_key(|c| match c {
            TypeAction::DropAttribute(..) => 0,
            TypeAction::AlterAttribute(..) => 1,
            _ => 2,
        });
        Ok(TypeAction::Attributes(changes))
    }

    fn drop_behaviour(&mut self) {
        if !self.eat_kw("cascade") { self.eat_kw("restrict"); }
    }

    /// `(subtype = type, ...)` of a range type.
    fn range_def(&mut self) -> Result<RangeDef,SqlError> {
        self.expect(&TokenKind::LParen)?;
        let mut subtype = None;
        let mut names: [Option<String>;5] = Default::default();
        const ATTRIBUTES: [&str;5] = ["subtype_opclass","collation","canonical","subtype_diff","multirange_type_name"];
        loop {
            let at = self.start();
            let attribute = self.label()?;
            if !self.is_op("=") { return Err(self.unexpected()); }
            self.bump();
            let twice = if attribute == "subtype" {
                subtype.replace(self.type_name()?).is_some()
            } else {
                let Some(slot) = ATTRIBUTES.iter().position(|a| *a == attribute).and_then(|i| names.get_mut(i)) else {
                    return Err(SqlError::new("42601",format!("type attribute \"{}\" not recognized",attribute)));
                };
                let mut name = self.label()?;
                if self.eat(&TokenKind::Dot) { name = format!("{}.{}",name,self.label()?); }
                slot.replace(name).is_some()
            };
            if twice { return Err(SqlError::at("42601","conflicting or redundant options".to_string(),at)); }
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        let Some(subtype) = subtype else {
            return Err(SqlError::new("42601","type attribute \"subtype\" is required".to_string()));
        };
        let [opclass,collation,canonical,diff,multirange] = names;
        Ok(RangeDef { subtype,opclass,collation,canonical,diff,multirange })
    }

    pub(super) fn type_ddl(&mut self) -> Result<Statement,SqlError> {
        use TypeAction::*;
        let start = self.start();
        let create = self.eat_kw("create");
        if !create { self.expect_kw("alter")?; }
        let domain = self.eat_kw("domain");
        if !domain { self.expect_kw("type")?; }
        let n = self.qualified_name()?;
        let action = if !create && self.eat_kw("owner") {
            self.expect_kw("to")?;
            TypeAction::Owner(self.label()?,domain)
        } else if domain && create {
            self.eat_kw("as");
            let ty = self.type_name()?;
            let mut actions = Vec::new();
            while !self.at_eof() && !self.is(&TokenKind::Semicolon) {
                actions.push(self.domain_action(false)?);
            }
            Domain(ty,actions)
        } else if !create && self.is_kw("rename") && matches!(&self.peek_n(1).kind,TokenKind::Word { text,.. } if text == "to") {
            self.bump();
            self.bump();
            Rename(self.col_id()?.name,domain)
        } else if !create && self.is_kw("set") && matches!(&self.peek_n(1).kind,TokenKind::Word { text,.. } if text == "schema") {
            self.bump();
            self.bump();
            SetSchema(self.col_id()?.name,domain)
        } else if domain { AlterDomain(self.domain_action(true)?) }
        else if create {
            self.expect_kw("as")?;
            if self.eat_kw("range") {
                let def = self.range_def()?;
                let src = self.src.get(start..self.start()).ok_or_else(|| self.unexpected())?.trim().to_string();
                return Ok(Statement::TypeDdl(n,Range(Box::new(def)),src));
            }
            let labels = self.eat_kw("enum");
            self.expect(&TokenKind::LParen)?;
            let mut values = Vec::new();
            let mut fields = Vec::new();
            if !self.eat(&TokenKind::RParen) {
                loop {
                    if labels { values.push(self.enum_label()?); }
                    else { fields.push((self.col_id()?.name,self.type_name()?)); }
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
            }
            if labels { Enum(values) } else { Composite(fields) }
        } else if self.eat_kw("drop") {
            self.attribute_changes("drop")?
        } else if self.eat_kw("alter") {
            self.attribute_changes("alter")?
        } else if self.eat_kw("add") {
            if self.is_kw("attribute") {
                let change = self.attribute_changes("add")?;
                let src = self.src.get(start..self.start()).ok_or_else(|| self.unexpected())?.trim().to_string();
                return Ok(Statement::TypeDdl(n,change,src));
            }
            self.expect_kw("value")?;
            let skip = self.eat_kw("if");
            if skip { self.expect_kw("not")?; self.expect_kw("exists")?; }
            let value = self.enum_label()?;
            let before = self.eat_kw("before");
            let place = if before || self.eat_kw("after") { Some((before,self.enum_label()?)) } else { None };
            AddValue(value,place,skip)
        } else {
            self.expect_kw("rename")?;
            if self.eat_kw("attribute") {
                let field = self.col_id()?.name;
                self.expect_kw("to")?;
                let to = self.col_id()?.name;
                let cascade = self.cascades();
                let src = self.src.get(start..self.start()).ok_or_else(|| self.unexpected())?.trim().to_string();
                return Ok(Statement::TypeDdl(n,RenameAttribute(field,to,cascade),src));
            }
            self.expect_kw("value")?;
            let old = self.enum_label()?;
            self.expect_kw("to")?;
            RenameValue(old,self.enum_label()?)
        };
        let src = self.src.get(start..self.start()).ok_or_else(|| self.unexpected())?.trim().to_string();
        Ok(Statement::TypeDdl(n,action,src))
    }

    pub(super) fn with_data(&mut self) -> Result<bool,SqlError> {
        if !self.eat_kw("with") { return Ok(true); }
        let no = self.eat_kw("no");
        self.expect_kw("data")?;
        Ok(!no)
    }

    pub(super) fn on_commit(&mut self) -> Result<OnCommit,SqlError> {
        if !self.eat_kw("on") { return Ok(OnCommit::Preserve); }
        self.expect_kw("commit")?;
        if self.eat_kw("drop") { return Ok(OnCommit::Drop); }
        let delete = self.eat_kw("delete");
        if !delete { self.expect_kw("preserve")?; }
        self.expect_kw("rows")?;
        Ok(if delete { OnCommit::Delete } else { OnCommit::Preserve })
    }

    pub(super) fn table_statement(&mut self, temporary:bool) -> Result<Statement,SqlError> {
        let start = self.pos;
        self.expect_kw("table")?;
        let if_not_exists = self.eat_kw("if");
        if if_not_exists { self.expect_kw("not")?; self.expect_kw("exists")?; }
        let name = self.qualified_name()?;
        // A list of names alone introduces CTAS. A type following the
        // first name belongs to an ordinary table declaration.
        let columns = if self.is(&TokenKind::LParen) &&
            matches!(self.peek_n(2).kind,TokenKind::Comma|TokenKind::RParen)
            && !matches!(self.peek_n(1).kind,TokenKind::RParen) {
            self.name_list()?
        } else if matches!(self.keyword(),Some("as" | "with" | "without" | "using" | "tablespace")) || temporary && self.is_kw("on") {
            Vec::new()
        } else {
            self.pos = start;
            let table = self.create_table()?;
            if !temporary { return Ok(Statement::CreateTable(table)); }
            let action = self.on_commit()?;
            self.tablespace()?;
            return Ok(Statement::Temporary(table,action));
        };
        let parameters = self.table_parameters()?;
        let action = if temporary { Some(self.on_commit()?) } else { None };
        self.tablespace()?;
        self.expect_kw("as")?;
        let table = CreateTable { name, if_not_exists, parameters, ..CreateTable::default() };
        let query = Box::new(self.select()?);
        Ok(Statement::TableAs(table,action,columns,query,self.with_data()?))
    }

    pub(super) fn view(&mut self, replace: bool, temporary: bool) -> Result<Statement,SqlError> {
        let materialized = !replace && !temporary && self.eat_kw("materialized");
        self.expect_kw("view")?;
        let skip = materialized && self.eat_kw("if");
        if skip { self.expect_kw("not")?; self.expect_kw("exists")?; }
        let name = self.qualified_name()?;
        let columns = if self.is(&TokenKind::LParen) { self.name_list()? } else { Vec::new() };
        let parameters = if materialized { self.table_parameters()? }
            else if self.eat_kw("with") { self.parameters()? } else { Vec::new() };
        if materialized { self.tablespace()?; }
        self.expect_kw("as")?;
        let start = self.start();
        let query = Box::new(self.select()?);
        if self.into.is_some() {
            return Err(SqlError::new("0A000", String::from("views must not contain SELECT INTO")));
        }
        let source = self.src.get(start..self.start()).ok_or_else(|| self.unexpected())?.trim().to_string();
        let populated = !materialized || self.with_data()?;
        let mut check = String::new();
        if !materialized && self.eat_kw("with") {
            check = if self.eat_kw("local") { "LOCAL" } else { self.eat_kw("cascaded"); "CASCADED" }.to_string();
            self.expect_kw("check")?;
            self.expect_kw("option")?;
        }
        Ok(Statement::View(View { name,replace,temporary,materialized,parameters,skip,populated,columns,check,query,source }))
    }

    pub(super) fn timing(&mut self) -> Result<Option<bool>,SqlError> {
        let no = self.is_kw("not") && self.is_kw_n(1,"deferrable");
        if no { self.bump(); }
        let mut mode = if self.eat_kw("deferrable") && !no { Some(false) } else { None };
        if self.eat_kw("initially") {
            if self.eat_kw("deferred") {
                if no { return Err(self.unexpected()); }
                mode = Some(true);
            } else { self.expect_kw("immediate")?; }
        }
        Ok(mode)
    }

    pub(super) fn nulls_equal(&mut self) -> Result<bool,SqlError> {
        if !self.eat_kw("nulls") { return Ok(false); }
        let equal = self.eat_kw("not");
        self.expect_kw("distinct")?;
        Ok(equal)
    }

    /// The optional `INCLUDE (columns)` of a key constraint.
    pub(super) fn include_list(&mut self) -> Result<Vec<Ident>,SqlError> {
        if self.eat_kw("include") { self.name_list() } else { Ok(Vec::new()) }
    }

    pub(super) fn unique_key(&mut self) -> Result<(Vec<Ident>,KeyOptions),SqlError> {
        let exclude = self.eat_kw("exclude");
        let mut columns = Vec::new();
        let mut nulls_equal = false;
        let mut access = None;
        let mut include = Vec::new();
        let mut elements = Vec::new();
        if exclude {
            let method = if self.eat_kw("using") { self.label()?.to_ascii_lowercase() } else { "btree".to_string() };
            let mut spec = Access { method, ..Access::default() };
            self.expect(&TokenKind::LParen)?;
            loop {
                let element = self.index_key()?;
                if let ExprKind::Column { table: None, name } = &element.kind {
                    columns.push(Ident { name: name.clone(), position: element.position });
                }
                elements.push(element);
                let class = self.opclass()?;
                spec.parameters.push(self.opclass_parameters(&class)?);
                spec.opclasses.push(class);
                self.expect_kw("with")?;
                spec.operators.push(self.exclusion_operator()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
            include = self.include_list()?;
            spec.options = self.index_with()?.1;
            self.index_tablespace()?;
            if columns.len() == elements.len() { elements.clear(); }
            if self.eat_kw("where") {
                self.expect(&TokenKind::LParen)?;
                spec.predicate = Some(self.expr()?);
                self.expect(&TokenKind::RParen)?;
            }
            let plain = spec.method == "btree" && spec.operators.iter().all(|o| o == "=") && spec.options.is_empty()
                && spec.predicate.is_none() && spec.opclasses.iter().all(Option::is_none);
            if !plain { access = Some(Box::new(spec)); }
        } else {
            self.expect_kw("unique")?;
            nulls_equal = self.nulls_equal()?;
            columns = self.name_list()?;
            include = self.include_list()?;
            self.index_tablespace()?;
        }
        Ok((columns,KeyOptions { mode:self.timing()?,exclude,nulls_equal,access,include,elements }))
    }

    /// `op` or `OPERATOR(schema.op)` after WITH in an exclusion element.
    pub(super) fn exclusion_operator(&mut self) -> Result<String,SqlError> {
        if self.eat_kw("operator") {
            self.expect(&TokenKind::LParen)?;
            if matches!(self.peek().kind,TokenKind::Word {..}) {
                self.label()?;
                self.expect(&TokenKind::Dot)?;
            }
            let op = self.op().map(str::to_string).ok_or_else(|| self.unexpected())?;
            self.bump();
            self.expect(&TokenKind::RParen)?;
            return Ok(op);
        }
        let op = self.op().map(str::to_string).ok_or_else(|| self.unexpected())?;
        self.bump();
        Ok(op)
    }

    /// An optional operator class name after an index element.
    pub(super) fn opclass(&mut self) -> Result<Option<String>,SqlError> {
        match self.keyword() {
            None if !matches!(self.peek().kind,TokenKind::Word {..}) => return Ok(None),
            Some("asc" | "desc" | "nulls" | "with" | "collate") => return Ok(None),
            _ => {}
        }
        let mut name = self.label()?;
        if self.eat(&TokenKind::Dot) { name = self.label()?; }
        Ok(Some(name))
    }

    /// The `(name = value, ...)` that may follow a written operator class.
    pub(super) fn opclass_parameters(&mut self, class: &Option<String>) -> Result<Vec<(String,String)>,SqlError> {
        if class.is_some() && self.is(&TokenKind::LParen) { self.parameters() } else { Ok(Vec::new()) }
    }

    /// `TABLESPACE name`, if written. Only the default one exists.
    pub(super) fn tablespace(&mut self) -> Result<(),SqlError> {
        if !self.eat_kw("tablespace") { return Ok(()); }
        let name = self.col_id()?.name;
        match name.as_str() {
            "pg_default" => Ok(()),
            "pg_global" => Err(SqlError::new("22023", "only shared relations can be placed in pg_global tablespace".to_string())),
            _ => Err(SqlError::new("42704", format!("tablespace \"{}\" does not exist", name))),
        }
    }

    /// The `USING INDEX TABLESPACE name` of a key constraint.
    pub(super) fn index_tablespace(&mut self) -> Result<(),SqlError> {
        if self.is_kw("using") && self.is_kw_n(1,"index") && self.is_kw_n(2,"tablespace") {
            self.bump();
            self.bump();
            self.tablespace()?;
        }
        Ok(())
    }

    /// `WITH (name [= value], ...)` storage parameters of an index, in
    /// written order; fillfactor also appears separately.
    pub(super) fn index_with(&mut self) -> Result<(Option<i64>,Vec<(String,String)>),SqlError> {
        let mut fillfactor = None;
        if !self.eat_kw("with") { return Ok((None,Vec::new())); }
        let options = self.parameters()?;
        if let Some((_,value)) = options.iter().rev().find(|(name,_)| name == "fillfactor") {
            fillfactor = Some(value.parse::<i64>().map_err(|_| SqlError::new("22023",
                format!("invalid value for integer option \"fillfactor\": {}",value)))?);
        }
        Ok((fillfactor,options))
    }

    /// `([namespace.]name [= value], ...)`; a name alone stands for `true`.
    pub(super) fn parameters(&mut self) -> Result<Vec<(String,String)>,SqlError> {
        let mut options = Vec::new();
        self.expect(&TokenKind::LParen)?;
        loop {
            let name = self.parameter()?;
            let mut value = "true".to_string();
            if self.is_op("=") {
                self.bump();
                let negative = self.is_op("-");
                if negative || self.is_op("+") { self.bump(); }
                value = match &self.peek().kind {
                    TokenKind::Number(n) | TokenKind::String(n) => n.clone(),
                    TokenKind::Word { text, .. } => text.clone(),
                    _ => return Err(self.unexpected()),
                };
                self.bump();
                if negative { value = format!("-{}",value); }
            }
            options.push((name,value));
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(options)
    }

    fn parameter(&mut self) -> Result<String,SqlError> {
        let mut name = self.label()?.to_ascii_lowercase();
        if self.eat(&TokenKind::Dot) { name = format!("{}.{}",name,self.label()?.to_ascii_lowercase()); }
        Ok(name)
    }

    /// The names in `RESET (...)`.
    pub(super) fn reset_parameters(&mut self) -> Result<Vec<String>,SqlError> {
        let mut names = Vec::new();
        self.expect(&TokenKind::LParen)?;
        loop {
            names.push(self.parameter()?);
            if self.is_op("=") { return Err(SqlError::new("42601","RESET must not include values for parameters".to_string())); }
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(names)
    }

    /// `COLLATE name`, placed at its keyword.
    pub(super) fn collate_clause(&mut self) -> Result<Ident,SqlError> {
        let position = self.bump().start;
        Ok(Ident { position, ..self.collation_name()? })
    }

    /// `[schema.]name` of a collation; `position` is its own start.
    pub(super) fn collation_name(&mut self) -> Result<Ident,SqlError> {
        let position = self.start();
        let mut name = self.label()?;
        if self.eat(&TokenKind::Dot) { name = format!("{}\0{}",name,self.label()?); }
        Ok(Ident { name,position })
    }

    pub(super) fn index_key(&mut self) -> Result<Expr,SqlError> {
        if self.eat(&TokenKind::LParen) {
            let e = self.expr()?;
            self.expect(&TokenKind::RParen)?;
            if self.is_kw("collate") { self.collated(e) } else { Ok(e) }
        } else {
            self.unary()
        }
    }

    /// `expr COLLATE name`, at the keyword.
    pub(super) fn collated(&mut self, expr: Expr) -> Result<Expr,SqlError> {
        let at = self.bump().start;
        let name = self.collation_name()?;
        let name = self.node(ExprKind::String(name.name), name.position)?;
        self.node(ExprKind::Function { name: "#collate".to_string(),
            args: vec![expr, name], star: false, distinct: false,builtin:true }, at)
    }

    pub(super) fn create_table(&mut self) -> Result<CreateTable, SqlError> {
        self.bump();
        let if_not_exists = if self.eat_kw("if") {
            self.expect_kw("not")?;
            self.expect_kw("exists")?;
            true
        } else {
            false
        };
        let name = self.qualified_name()?;
        if self.is_kw("partition") { return self.partition_of(name, if_not_exists); }
        if self.is_kw("of") { return self.typed_table(name, if_not_exists); }
        let mut table = CreateTable { name, if_not_exists, ..CreateTable::default() };
        self.expect(&TokenKind::LParen)?;
        if !self.eat(&TokenKind::RParen) { self.table_elements(&mut table)?; }
        if self.eat_kw("inherits") {
            self.expect(&TokenKind::LParen)?;
            loop {
                table.inherits.push(self.qualified_name()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
        }
        table.partition = self.partition_by()?;
        table.parameters = self.table_parameters()?;
        self.tablespace()?;
        Ok(table)
    }

    /// The rest of `CREATE TABLE name OF type ...`.
    fn typed_table(&mut self, name: QualifiedName, if_not_exists: bool) -> Result<CreateTable, SqlError> {
        self.expect_kw("of")?;
        let of = self.qualified_name()?;
        let mut table = CreateTable { name, if_not_exists, of_type: Some(of), ..CreateTable::default() };
        if self.eat(&TokenKind::LParen) {
            self.untyped = true;
            let elements = self.table_elements(&mut table);
            self.untyped = false;
            elements?;
        }
        table.partition = self.partition_by()?;
        table.parameters = self.table_parameters()?;
        self.tablespace()?;
        Ok(table)
    }

    /// The columns and constraints of a table, up to the closing parenthesis.
    pub(super) fn table_elements(&mut self, t: &mut CreateTable) -> Result<(), SqlError> {
        loop {
            if self.is_kw("like") && !self.untyped {
                let like = self.like(t.columns.len())?;
                t.like.push(like);
            } else { self.table_element(&t.name, &mut t.columns, &mut t.primary_key, &mut t.key_name, &mut t.primary_mode, &mut t.primary_include, &mut t.unique, &mut t.constraints)?; }
            if !self.eat(&TokenKind::Comma) { return self.expect(&TokenKind::RParen).map(|_| ()); }
        }
    }

    /// What follows the partitioning of a table: `USING heap`,
    /// `WITH (...)`, `WITHOUT OIDS`.
    pub(super) fn table_parameters(&mut self) -> Result<Vec<(String,String)>,SqlError> {
        let using = if self.eat_kw("using") { Some(self.col_id()?.name) } else { None };
        let mut parameters = Vec::new();
        if self.is_kw("without") && self.is_kw_n(1,"oids") {
            self.bump(); self.bump();
        } else if self.eat_kw("with") {
            parameters = self.parameters()?;
        }
        parameters.extend(using.map(|method| (crate::ACCESS_METHOD.to_string(),method)));
        Ok(parameters)
    }

    /// `LIKE source {INCLUDING | EXCLUDING} ...`.
    fn like(&mut self, at: usize) -> Result<Like,SqlError> {
        self.bump();
        let source = self.qualified_name()?;
        let mut options = 0u16;
        loop {
            let adds = self.eat_kw("including");
            if !adds && !self.eat_kw("excluding") { break; }
            let what = match self.keyword() {
                Some("all") => Like::ALL, Some("comments") => Like::COMMENTS, Some("compression") => Like::COMPRESSION,
                Some("constraints") => Like::CONSTRAINTS, Some("defaults") => Like::DEFAULTS, Some("generated") => Like::GENERATED,
                Some("identity") => Like::IDENTITY, Some("indexes") => Like::INDEXES, Some("statistics") => Like::STATISTICS,
                Some("storage") => Like::STORAGE, _ => return Err(self.unexpected()),
            };
            self.bump();
            if adds { options |= what; } else { options &= !what; }
        }
        Ok(Like { at, source, options })
    }

    pub(super) fn table_element(
        &mut self,
        table: &QualifiedName,
        columns: &mut Vec<ColumnDef>,
        primary_key: &mut Option<Vec<Ident>>,
        key_name: &mut Option<String>,
        primary_mode: &mut Option<bool>,
        primary_include: &mut Vec<Ident>,
        unique: &mut Vec<(Option<String>, Vec<Ident>,KeyOptions)>,
        constraints: &mut Vec<Constraint>,
    ) -> Result<(), SqlError> {
        let position = self.start();
        let named = self.eat_kw("constraint");
        let constraint = if named { Some(self.col_id()?.name) } else { None };
        let pk_taken = primary_key.is_some() || columns.iter().any(|c| c.primary_key);
        if (0..4).any(|n| self.is_kw_n(n,"using") && self.is_kw_n(n+1,"index") && !self.is_kw_n(n+2,"tablespace"))
            && matches!(self.keyword(), Some("primary" | "unique")) {
            return Err(SqlError::at("0A000", String::from("cannot use an existing index in CREATE TABLE"), position));
        }
        match self.keyword() {
            Some("primary") => {
                self.bump();
                self.expect_kw("key")?;
                self.expect(&TokenKind::LParen)?;
                let mut list = Vec::new();
                loop {
                    list.push(self.col_id()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen)?;
                if pk_taken {
                    return Err(SqlError::at(
                        codes::INVALID_TABLE_DEFINITION,
                        format!("multiple primary keys for table \"{}\" are not allowed", table.name),
                        position,
                    ));
                }
                *primary_include = self.include_list()?;
                self.index_tablespace()?;
                *primary_mode = self.timing()?;
                *key_name = constraint;
                *primary_key = Some(list);
                Ok(())
            }
            Some("unique" | "exclude") => {
                let (columns,options) = self.unique_key()?;
                unique.push((constraint,columns,options));
                Ok(())
            }
            Some("check" | "foreign") => {
                constraints.push(self.constraint(constraint, None)?);
                Ok(())
            }
            _ if named => Err(self.unexpected()),
            _ => {
                let column = self.column_def(table, pk_taken)?;
                columns.push(column);
                Ok(())
            }
        }
    }

    /// A column definition. `pk_taken` says an earlier element already declared the primary key.
    pub(super) fn column_def(&mut self, table: &QualifiedName, pk_taken: bool) -> Result<ColumnDef, SqlError> {
        let name = self.col_id()?;
        let type_name = if self.untyped {
            if self.eat_kw("with") { self.expect_kw("options")?; }
            TypeName { dimensions: 0, name: String::new(), modifiers: Vec::new(), position: name.position }
        } else { self.type_name()? };
        let mut storage = None;
        if !self.untyped && self.is_kw("storage") { self.bump(); storage = Some(self.label()?); }
        let mut compression = None;
        if !self.untyped && self.is_kw("compression") { self.bump(); compression = Some(self.label()?); }
        let mut not_null = false;
        let mut identity = None;
        let mut constraints = Vec::new();
        let mut explicit_null = false;
        let mut primary_key = false;
        let mut primary_mode = None;
        let mut key_name = None;
        let mut unique = false;
        let mut options = KeyOptions::default();
        let mut generated = None;
        let mut collation = None;
        let mut unique_name = None;
        let mut default: Option<Expr> = None;
        loop {
            let position = self.start();
            let named = self.eat_kw("constraint");
            let constraint = if named { Some(self.col_id()?.name) } else { None };
            match self.keyword() {
                Some("not") => {
                    self.bump();
                    self.expect_kw("null")?;
                    not_null = true;
                }
                Some("null") => {
                    self.bump();
                    explicit_null = true;
                }
                Some("primary") => {
                    self.bump();
                    self.expect_kw("key")?;
                    if primary_key || pk_taken {
                        return Err(SqlError::at(
                            codes::INVALID_TABLE_DEFINITION,
                            format!("multiple primary keys for table \"{}\" are not allowed", table.name),
                            position,
                        ));
                    }
                    primary_key = true;
                    self.index_tablespace()?;
                    primary_mode = self.timing()?;
                    key_name = constraint;
                }
                Some("unique") => {
                    self.bump();
                    unique = true;
                    options.nulls_equal = self.nulls_equal()?;
                    self.index_tablespace()?;
                    options.mode = self.timing()?;
                    unique_name = constraint;
                }
                Some("default") => {
                    self.bump();
                    if default.is_some() {
                        return Err(SqlError::at(
                            codes::SYNTAX_ERROR,
                            format!(
                                "multiple default values specified for column \"{}\" of table \"{}\"",
                                name.name, table.name
                            ),
                            position,
                        ));
                    }
                    // PostgreSQL takes a `b_expr` here, which stops before `IS`, `NOT`, `AND` and `OR`.
                    self.enter()?;
                    let value = self.comparison();
                    self.leave();
                    default = Some(value?);
                }
                Some("check" | "references") => constraints.push(self.constraint(constraint, Some(name.clone()))?),
                Some("generated") => {
                    if self.is_kw_n(1,"always") && self.is_kw_n(2,"as") && !self.is_kw_n(3,"identity") {
                        self.bump(); self.bump(); self.bump();
                        self.expect(&TokenKind::LParen)?;
                        generated = Some(self.expr()?);
                        self.expect(&TokenKind::RParen)?;
                        self.expect_kw("stored")?;
                    } else {
                        identity = Some(self.identity()?);
                        not_null = true;
                    }
                }
                Some("collate") => {
                    collation = Some(self.collate_clause()?);
                }
                _ if named => return Err(self.unexpected()),
                _ => break,
            }
            if not_null && explicit_null {
                return Err(SqlError::at(
                    codes::SYNTAX_ERROR,
                    format!("conflicting NULL/NOT NULL declarations for column \"{}\" of table \"{}\"", name.name, table.name),
                    position,
                ));
            }
        }
        Ok(ColumnDef { collation, storage, compression, primary_mode, options, generated, constraints, identity, name, type_name, not_null, primary_key, key_name, unique, unique_name, default })
    }
}
