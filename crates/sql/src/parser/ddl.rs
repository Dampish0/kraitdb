//! CREATE, ALTER and DROP, by the kind of object, and VACUUM and ANALYZE.

use super::*;

impl<'a> Parser<'a> {
    pub(super) fn create(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        let position = self.start();
        let replace = self.eat_kw("or");
        if replace { self.expect_kw("replace")?; }
        let temporary = self.eat_kw("temp") || self.eat_kw("temporary");
        if self.is_kw("view") || self.is_kw("materialized") { return self.view(replace,temporary); }
        if replace { return Err(unsupported("CREATE OR REPLACE",position)); }
        if temporary && self.is_kw("sequence") {
            let mut stmt = self.sequence(false)?;
            if let Statement::Sequence { options,.. } = &mut stmt { options.temporary = true; }
            return Ok(stmt);
        }
        if temporary { return self.table_statement(true); }
        if self.is_kw("unlogged") { return self.unlogged(position); }
        if self.is_kw("extension") { return self.extension(true); }
        if self.eat_kw("statistics") { return self.create_statistics(); }
        match self.keyword() {
            Some("schema") => {
                self.bump();
                let skip = self.eat_kw("if");
                if skip { self.expect_kw("not")?; self.expect_kw("exists")?; }
                let name = self.col_id()?.name;
                let owner = if self.eat_kw("authorization") { Some(self.label()?) } else { None };
                Ok(Statement::CreateSchema(name, skip, owner))
            }
            Some("sequence") => self.sequence(false),
            Some("unique" | "index") => {
                let unique = self.eat_kw("unique");
                self.expect_kw("index")?;
                let concurrently = self.eat_kw("concurrently");
                let if_not_exists = self.eat_kw("if");
                if if_not_exists { self.expect_kw("not")?; self.expect_kw("exists")?; }
                let name = if self.is_kw("on") && !if_not_exists { None } else { Some(self.col_id()?.name) };
                self.expect_kw("on")?;
                let only = self.eat_kw("only");
                let table = self.qualified_name()?;
                let method = if self.eat_kw("using") { self.label()?.to_ascii_lowercase() } else { "btree".to_string() };
                self.expect(&TokenKind::LParen)?;
                let mut columns = Vec::new();
                let mut opclasses = Vec::new();
                let mut class_schemas = Vec::new();
                let mut parameters = Vec::new();
                loop {
                    let col = self.index_key()?;
                    class_schemas.push(match &self.peek().kind {
                        TokenKind::Word { text, .. } if self.peek_n(1).kind == TokenKind::Dot => Some(text.clone()),
                        _ => None,
                    });
                    let class = self.opclass()?;
                    parameters.push(self.opclass_parameters(&class)?);
                    opclasses.push(class);
                    let desc = self.eat_kw("desc");
                    if !desc { self.eat_kw("asc"); }
                    let first = if self.eat_kw("nulls") {
                        if self.eat_kw("first") { true } else { self.expect_kw("last")?; false }
                    } else { desc };
                    columns.push((col, desc, first));
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
                let include = if self.eat_kw("include") { self.name_list()? } else { Vec::new() };
                let nulls_equal = self.nulls_equal()?;
                let (fillfactor,options) = self.index_with()?;
                self.tablespace()?;
                let predicate = self.where_clause()?;
                let access = if method == "btree" && options.is_empty() && opclasses.iter().all(Option::is_none) { None }
                    else { Some(Box::new(Access { method, opclasses, class_schemas, parameters, options, ..Access::default() })) };
                Ok(Statement::CreateIndex(CreateIndex { only, concurrently, name, table, unique, if_not_exists, columns, include, predicate, nulls_equal, fillfactor, access }))
            }
            Some("table") => self.table_statement(false),
            Some("temp") | Some("temporary") | Some("global") | Some("local") => {
                Err(unsupported("temporary and unlogged tables", position))
            }
            Some(w) => Err(unsupported(&format!("CREATE {}", w.to_ascii_uppercase()), position)),
            None => Err(self.unexpected()),
        }
    }

    /// `CREATE UNLOGGED`: only tables, written out or `AS` a query.
    fn unlogged(&mut self, position: usize) -> Result<Statement, SqlError> {
        self.bump();
        if self.is_kw("view") {
            return Err(SqlError::new(codes::SYNTAX_ERROR,
                String::from("views cannot be unlogged because they do not have storage")));
        }
        if self.is_kw("materialized") {
            return Err(SqlError::new("0A000", String::from("materialized views cannot be unlogged")));
        }
        if !self.is_kw("table") { return Err(unsupported("unlogged sequences", position)); }
        let mut statement = self.table_statement(false)?;
        if let Statement::CreateTable(t) | Statement::TableAs(t, ..) = &mut statement { t.unlogged = true; }
        Ok(statement)
    }

    pub(super) fn alter(&mut self) -> Result<Statement, SqlError> {
        let mut skip = false;
        let statement = self.alter_statement(&mut skip)?;
        Ok(if skip { Statement::Existing(Box::new(statement)) } else { statement })
    }

    /// `skip` becomes true for `IF EXISTS`.
    fn alter_statement(&mut self, skip: &mut bool) -> Result<Statement, SqlError> {
        let at = self.bump().start;
        if self.is_kw("extension") { return self.alter_extension(); }
        if self.eat_kw("statistics") { return self.alter_statistics(); }
        if self.eat_kw("schema") {
            let name = self.col_id()?.name;
            if self.eat_kw("owner") {
                self.expect_kw("to")?;
                return Ok(Statement::Owner(QualifiedName { name,schema: None,position: at },true,self.label()?));
            }
            self.expect_kw("rename")?;
            self.expect_kw("to")?;
            return Ok(Statement::RenameSchema(name,self.col_id()?.name));
        }
        if self.is_kw("sequence") { return self.sequence(true); }
        if self.eat_kw("index") {
            *skip = self.eat_kw("if");
            if *skip { self.expect_kw("exists")?; }
            let name = self.qualified_name()?;
            if self.eat_kw("set") { return Ok(Statement::Alter(name,Alter::Set(self.parameters()?))); }
            if self.eat_kw("reset") { return Ok(Statement::Alter(name,Alter::Reset(self.reset_parameters()?))); }
            if self.eat_kw("attach") {
                self.expect_kw("partition")?;
                return Ok(Statement::Alter(name,Alter::AttachIndex(self.qualified_name()?)));
            }
            self.expect_kw("rename")?;
            self.expect_kw("to")?;
            return Ok(Statement::Alter(name,Alter::RenameIndex(self.col_id()?)));
        }
        let materialized = self.eat_kw("materialized");
        let view = self.eat_kw("view");
        if materialized && !view { return Err(self.unexpected()); }
        if !view && !self.eat_kw("table") { return Err(unsupported("ALTER", at)); }
        *skip = self.eat_kw("if");
        if *skip { self.expect_kw("exists")?; }
        let only = self.eat_kw("only");
        let table = self.qualified_name()?;
        if !only && self.is_op("*") { self.bump(); }
        if self.eat_kw("owner") {
            self.expect_kw("to")?;
            if view { return Ok(Statement::ViewOwner(table,materialized,self.label()?)); }
            return Ok(Statement::Owner(table,false,self.label()?));
        }
        let mut actions = Vec::new();
        loop {
        let action = if self.eat_kw("set") {
            if self.is(&TokenKind::LParen) { Alter::Set(self.parameters()?) }
            else if self.eat_kw("logged") { Alter::Persistence(false) }
            else if self.eat_kw("unlogged") { Alter::Persistence(true) }
            else if self.eat_kw("without") {
                if self.eat_kw("oids") { Alter::Set(Vec::new()) } else {
                    self.expect_kw("cluster")?;
                    Alter::Cluster(None)
                }
            } else {
                self.expect_kw("schema")?;
                Alter::SetSchema(self.col_id()?.name)
            }
        } else if self.eat_kw("reset") {
            Alter::Reset(self.reset_parameters()?)
        } else if self.eat_kw("replica") {
            self.expect_kw("identity")?;
            Alter::Replica(if self.eat_kw("full") { ReplicaIdentity::Full }
                else if self.eat_kw("nothing") { ReplicaIdentity::Nothing }
                else if self.eat_kw("default") { ReplicaIdentity::Default }
                else {
                    self.expect_kw("using")?;
                    self.expect_kw("index")?;
                    ReplicaIdentity::Index(self.col_id()?)
                })
        } else if self.eat_kw("cluster") {
            self.expect_kw("on")?;
            Alter::Cluster(Some(self.col_id()?))
        } else if self.eat_kw("add") {
            let position = self.start();
            let name = if self.eat_kw("constraint") { Some(self.col_id()?.name) } else { None };
            let primary = self.is_kw("primary") && self.is_kw_n(1,"key") && self.is_kw_n(2,"using") && self.is_kw_n(3,"index");
            if primary || self.is_kw("unique") && self.is_kw_n(1,"using") && self.is_kw_n(2,"index") {
                if primary { self.bump(); }
                self.bump(); self.bump(); self.bump();
                let index = self.col_id()?;
                Alter::UsingIndex { name, index, primary, mode: self.timing()?, position }
            } else if self.eat_kw("primary") {
                self.expect_kw("key")?;
                let columns = self.name_list()?;
                let include = self.include_list()?;
                self.index_tablespace()?;
                Alter::PrimaryKey { name, columns, include, mode:self.timing()?, position }
            } else if self.is_kw("unique") || self.is_kw("exclude") {
                let (columns,options) = self.unique_key()?;
                Alter::Unique { name, columns, options }
            } else if self.is_kw("check") || self.is_kw("foreign") {
                let rule = self.constraint(name, None)?;
                let invalid = self.eat_kw("not");
                if invalid { self.expect_kw("valid")?; }
                Alter::Constraint(rule, invalid)
            } else if name.is_some() {
                return Err(unsupported("ALTER TABLE ADD CONSTRAINT", position));
            } else {
                self.eat_kw("column");
                if self.eat_kw("if") {
                    self.expect_kw("not")?;
                    self.expect_kw("exists")?;
                    Alter::AddMissing(self.column_def(&table,false)?)
                } else { Alter::Add(self.column_def(&table, false)?) }
            }
        } else if self.eat_kw("drop") {
            if self.eat_kw("constraint") {
                let missing = self.eat_kw("if");
                if missing { self.expect_kw("exists")?; }
                let name = self.col_id()?;
                let cascade = self.eat_kw("cascade");
                if !cascade { self.eat_kw("restrict"); }
                Alter::DropConstraint(name,missing,cascade)
            }
            else {
                self.eat_kw("column");
                let skip = self.eat_kw("if");
                if skip { self.expect_kw("exists")?; }
                let col = self.col_id()?;
                let cascade = self.eat_kw("cascade");
                if !cascade { self.eat_kw("restrict"); }
                if skip { Alter::DropExisting(col,cascade) } else { Alter::Drop(col,cascade) }
            }
        } else if self.eat_kw("attach") {
            self.expect_kw("partition")?;
            Alter::Attach(self.qualified_name()?, self.partition_bound()?)
        } else if self.eat_kw("detach") {
            self.expect_kw("partition")?;
            let name = self.qualified_name()?;
            let concurrently = self.eat_kw("concurrently");
            if !concurrently { self.eat_kw("finalize"); }
            Alter::Detach(name,concurrently)
        } else if self.eat_kw("of") {
            Alter::Of(Some(self.qualified_name()?))
        } else if self.is_kw("not") && self.is_kw_n(1,"of") {
            self.bump(); self.bump();
            Alter::Of(None)
        } else if self.eat_kw("inherit") {
            Alter::Inherit(self.qualified_name()?)
        } else if self.is_kw("no") && self.is_kw_n(1,"inherit") {
            self.bump(); self.bump();
            Alter::NoInherit(self.qualified_name()?)
        } else if self.eat_kw("validate") {
            self.expect_kw("constraint")?;
            Alter::Validate(self.col_id()?)
        } else if self.eat_kw("alter") {
            self.eat_kw("column");
            let id = self.col_id()?;
            if self.is_kw("type") || self.is_kw("set") && self.is_kw_n(1,"data") {
                if self.eat_kw("set") { self.expect_kw("data")?; }
                self.expect_kw("type")?;
                let ty = self.type_name()?;
                let collation = if self.is_kw("collate") { Some(self.collate_clause()?) } else { None };
                let using = if self.eat_kw("using") { Some(self.expr()?) } else { None };
                Alter::ColumnType(id,ty,using,collation)
            } else if self.eat_kw("add") {
                let (always, opts) = self.identity()?;
                Alter::Identity(id, IdentityChange::Add(always, opts))
            } else if self.eat_kw("restart") {
                Alter::Identity(id, IdentityChange::Restart(self.restart_value()?))
            } else if self.eat_kw("reset") {
                Alter::ColumnReset(id, self.reset_parameters()?)
            } else {
                let set = self.eat_kw("set");
                if !set { self.expect_kw("drop")?; }
                if set && self.eat_kw("statistics") {
                    Alter::Statistics(id, self.signed()?)
                } else if set && self.is(&TokenKind::LParen) {
                    Alter::ColumnSet(id, self.parameters()?)
                } else if set && self.eat_kw("storage") {
                    Alter::Storage(id, self.label()?)
                } else if set && self.eat_kw("compression") {
                    Alter::Compression(id, self.label()?)
                } else if self.eat_kw("not") {
                    self.expect_kw("null")?;
                    Alter::NotNull(id, set)
                } else if self.eat_kw("default") {
                    Alter::Default(id,if set { Some(self.expr()?) } else { None })
                } else if set {
                    Alter::Identity(id, IdentityChange::Set(self.generated()?))
                } else {
                    self.expect_kw("identity")?;
                    let missing = self.eat_kw("if");
                    if missing { self.expect_kw("exists")?; }
                    Alter::Identity(id, IdentityChange::Drop(missing))
                }
            }
        } else if self.eat_kw("rename") {
            if self.eat_kw("to") {
                let rename = Alter::RenameRelation(self.col_id()?);
                return Ok(if view { Statement::AlterView(table,rename,materialized) } else { Statement::Alter(table,rename) });
            }
            let constraint = self.eat_kw("constraint");
            if !constraint { self.eat_kw("column"); }
            let old = self.col_id()?;
            self.expect_kw("to")?;
            if constraint { Alter::RenameConstraint(old,self.col_id()?) } else { Alter::Rename(old, self.col_id()?) }
        } else {
            return Err(unsupported("ALTER TABLE", self.start()));
        };
        actions.push(action);
        if view || !self.eat(&TokenKind::Comma) { break; }
        }
        let action = if actions.len()==1 { actions.pop().ok_or_else(||self.unexpected())? } else { Alter::Multiple(actions) };
        let action = if only && !view { Alter::Only(Box::new(action)) } else { action };
        Ok(if view { Statement::AlterView(table, action, materialized) } else { Statement::Alter(table, action) })
    }

    /// `VACUUM [FULL] [FREEZE] [VERBOSE] [ANALYZE]` or `VACUUM (options)`,
    /// and `ANALYZE [VERBOSE]` or `ANALYZE (options)`, then optional
    /// `table [(column, ...)]` targets.
    pub(super) fn maintenance(&mut self, vacuum: bool) -> Result<Statement, SqlError> {
        self.bump();
        let mut spec = Maintain::default();
        if self.eat(&TokenKind::LParen) {
            loop {
                let position = self.start();
                let name = self.label()?;
                let mut value = None;
                if !self.is(&TokenKind::Comma) && !self.is(&TokenKind::RParen) {
                    let negative = self.is_op("-");
                    if negative { self.bump(); }
                    let token = self.bump();
                    value = Some(match token.kind {
                        TokenKind::Word { text, .. } => text,
                        TokenKind::Number(text) if negative => format!("-{}", text),
                        TokenKind::Number(text) => text,
                        TokenKind::String(text) => text,
                        _ => return Err(self.unexpected()),
                    });
                }
                spec.options.push(MaintOption { name, value, position });
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
        } else if vacuum {
            spec.full = self.eat_kw("full");
            spec.freeze = self.eat_kw("freeze");
            spec.verbose = self.eat_kw("verbose");
            spec.analyze = self.eat_kw("analyze") || self.eat_kw("analyse");
        } else {
            spec.verbose = self.eat_kw("verbose");
        }
        while !self.at_eof() && !self.is(&TokenKind::Semicolon) {
            let name = self.qualified_name()?;
            let mut columns = Vec::new();
            if self.eat(&TokenKind::LParen) {
                loop {
                    columns.push(self.col_id()?);
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen)?;
            }
            spec.targets.push((name, columns));
            if !self.eat(&TokenKind::Comma) { break; }
        }
        let table = spec.targets.first().map(|t| t.0.clone());
        Ok(Statement::Maintenance { vacuum, table, spec: Box::new(spec) })
    }

    /// `CREATE EXTENSION [IF NOT EXISTS] name [WITH] [SCHEMA s] [VERSION v] [CASCADE]`
    /// and `DROP EXTENSION [IF EXISTS] name [CASCADE | RESTRICT]`.
    pub(super) fn extension(&mut self, create: bool) -> Result<Statement, SqlError> {
        self.bump();
        let skip = self.eat_kw("if");
        if skip {
            if create { self.expect_kw("not")?; }
            self.expect_kw("exists")?;
        }
        let mut names = vec![self.col_id()?.name];
        let mut schema = None;
        let mut cascade = false;
        if create {
            self.eat_kw("with");
            loop {
                if self.eat_kw("schema") { schema = Some(self.col_id()?.name); }
                else if self.eat_kw("version") {
                    if matches!(self.peek().kind, TokenKind::String(_)) { self.bump(); } else { self.col_id()?; }
                }
                else if self.eat_kw("cascade") { cascade = true; }
                else { break; }
            }
        } else {
            while self.eat(&TokenKind::Comma) { names.push(self.col_id()?.name); }
            cascade = self.eat_kw("cascade");
            if !cascade { self.eat_kw("restrict"); }
        }
        Ok(Statement::Extension { create, names, skip, schema, cascade, alter: false, version: None })
    }

    /// `ALTER EXTENSION name { SET SCHEMA s | UPDATE [TO v] }`, after `ALTER`.
    pub(super) fn alter_extension(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        let names = vec![self.col_id()?.name];
        let mut schema = None;
        let mut version = None;
        if self.eat_kw("set") {
            self.expect_kw("schema")?;
            schema = Some(self.col_id()?.name);
        } else {
            self.expect_kw("update")?;
            if self.eat_kw("to") {
                version = Some(match &self.peek().kind {
                    TokenKind::String(v) => { let v = v.clone(); self.bump(); v }
                    _ => self.col_id()?.name,
                });
            }
        }
        Ok(Statement::Extension { create: false, names, skip: false, schema, cascade: false, alter: true, version })
    }

    pub(super) fn drop(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        let position = self.start();
        if self.is_kw("extension") { return self.extension(false); }
        if self.eat_kw("statistics") { return self.drop_statistics(); }
        if self.eat_kw("schema") {
            let skip = self.eat_kw("if");
            if skip { self.expect_kw("exists")?; }
            let mut names = vec![self.col_id()?.name];
            while self.eat(&TokenKind::Comma) { names.push(self.col_id()?.name); }
            let cascade = self.eat_kw("cascade");
            if !cascade { self.eat_kw("restrict"); }
            return Ok(Statement::DropSchema(names,skip,cascade));
        }
        let domain = self.eat_kw("domain");
        let named = domain || self.eat_kw("type");
        let mat = !named && self.eat_kw("materialized");
        let view = !named && self.eat_kw("view");
        if mat && !view { return Err(self.unexpected()); }
        let index = !named && !view && self.eat_kw("index");
        let concurrently = index && self.eat_kw("concurrently");
        let sequence = !named && !view && !index && self.eat_kw("sequence");
        if !named && !view && !index && !sequence && !self.eat_kw("table") {
            return match self.keyword() {
                Some(w) => Err(unsupported(&format!("DROP {}", w.to_ascii_uppercase()), position)),
                None => Err(self.unexpected()),
            };
        }
        let if_exists = if self.eat_kw("if") {
            self.expect_kw("exists")?;
            true
        } else {
            false
        };
        let mut names = Vec::new();
        loop {
            // PostgreSQL reads the names of relations as lists, and complains
            // about a long one without a position.
            names.push(self.qualified_name().map_err(|e| match e.message.strip_prefix("improper qualified name") {
                Some(rest) if !named => SqlError::new(codes::SYNTAX_ERROR, format!("improper relation name{}", rest)),
                _ => e,
            })?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let cascade = if self.eat_kw("cascade") {
            true
        } else {
            self.eat_kw("restrict");
            false
        };
        let drop = DropTable { names, if_exists, cascade };
        Ok(if named { Statement::DropType(drop,domain) } else if view { Statement::DropView(drop,mat) } else if sequence { Statement::DropSequence(drop) } else if index { Statement::DropIndex(drop, concurrently) } else { Statement::DropTable(drop) })
    }

    /// `REINDEX [(options)] kind [CONCURRENTLY] [name]`.
    pub(super) fn reindex(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        let mut concurrently = false;
        if self.eat(&TokenKind::LParen) {
            loop {
                let position = self.start();
                let name = self.label()?;
                match name.to_ascii_lowercase().as_str() {
                    "concurrently" => concurrently = self.option_boolean(&name)?,
                    "verbose" => { self.option_boolean(&name)?; }
                    "tablespace" => { self.label()?; }
                    _ => return Err(SqlError::at(codes::SYNTAX_ERROR, format!("unrecognized REINDEX option \"{}\"", name), position)),
                }
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
        } else {
            self.eat_kw("verbose");
        }
        let kind = match self.keyword() {
            Some("index") => ReindexKind::Index,
            Some("table") => ReindexKind::Table,
            Some("schema") => ReindexKind::Schema,
            Some("database") => ReindexKind::Database,
            Some("system") => ReindexKind::System,
            _ => return Err(self.unexpected()),
        };
        self.bump();
        concurrently |= self.eat_kw("concurrently");
        let whole = matches!(kind, ReindexKind::Database | ReindexKind::System);
        let name = if whole && (self.at_eof() || self.is(&TokenKind::Semicolon)) { None }
            else if matches!(kind, ReindexKind::Index | ReindexKind::Table) { Some(self.qualified_name()?) }
            else {
                let id = self.col_id()?;
                Some(QualifiedName { schema: None, name: id.name, position: id.position })
            };
        Ok(Statement::Reindex(Reindex { kind, name, concurrently }))
    }

    /// The value of a parenthesized utility option; a bare name means true.
    fn option_boolean(&mut self, name: &str) -> Result<bool, SqlError> {
        if self.is(&TokenKind::Comma) || self.is(&TokenKind::RParen) { return Ok(true); }
        let value = match self.bump().kind {
            TokenKind::Word { text, .. } => text,
            TokenKind::Number(text) | TokenKind::String(text) => text,
            _ => return Err(self.unexpected()),
        };
        match value.to_ascii_lowercase().as_str() {
            "true" | "on" | "1" => Ok(true),
            "false" | "off" | "0" => Ok(false),
            _ => Err(SqlError::new(codes::SYNTAX_ERROR, format!("{} requires a Boolean value", name))),
        }
    }

    /// `CLUSTER [VERBOSE] [table [USING index]]`, and the older `index ON table`.
    pub(super) fn cluster(&mut self) -> Result<Statement, SqlError> {
        self.bump();
        if self.eat(&TokenKind::LParen) {
            loop {
                let position = self.start();
                let name = self.label()?;
                if !name.eq_ignore_ascii_case("verbose") {
                    return Err(SqlError::at(codes::SYNTAX_ERROR, format!("unrecognized CLUSTER option \"{}\"", name), position));
                }
                self.option_boolean(&name)?;
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen)?;
        } else {
            self.eat_kw("verbose");
        }
        let mut statement = Cluster { table: None, index: None };
        if !self.at_eof() && !self.is(&TokenKind::Semicolon) {
            let first = self.qualified_name()?;
            if self.eat_kw("on") {
                statement.index = Some(Ident { name: first.name, position: first.position });
                statement.table = Some(self.qualified_name()?);
            } else {
                statement.table = Some(first);
                if self.eat_kw("using") { statement.index = Some(self.col_id()?); }
            }
        }
        Ok(Statement::Cluster(statement))
    }
}
