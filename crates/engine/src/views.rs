//! A view pins FROM entries to relation OIDs. Rebind the stored SQL on
//! expansion so heap/index selection uses the transaction's current catalog.
use super::*;

#[derive(Clone)]
pub(crate) struct Definition {
    pub materialized: bool,
    pub populated: bool,
    pub source: String,
    pub check: String,
    pub dependencies: Vec<u32>,
}

fn invalid() -> SqlError { SqlError::new("XX001","invalid view definition".to_string()) }

impl Table {
    pub fn kind(&self) -> &'static str {
        match &self.view {
            Some(v) if v.materialized => "materialized view",
            Some(_) => "view",
            None => "table",
        }
    }
}

fn references(s: &mut Select) -> impl Iterator<Item=&mut sql::TableRef> {
    s.from.iter_mut().flat_map(|f| std::iter::once(&mut f.first).chain(f.joins.iter_mut().map(|j| &mut j.table)))
        .filter(|r| r.function.is_none() && r.derived.is_none())
}

impl Definition {
    pub fn query(&self, db: &Engine) -> Result<Select,SqlError> {
        let mut s = match sql::parse(&self.source)?.pop() {
            Some(Statement::Select(s)) => s,
            _ => return Err(invalid()),
        };
        let mut ids = self.dependencies.iter();
        for r in references(&mut s) {
            let id = ids.next().ok_or_else(invalid)?;
            let t = db.tables.values().chain(db.virtuals.values()).find(|t| t.oid == *id).ok_or_else(invalid)?;
            if r.name.name != t.name && r.alias.is_none() { r.alias = Some(r.name.name.clone()); }
            r.name.name = t.name.clone();
            r.name.schema = Some(db.space_name(t.schema).to_string());
        }
        if ids.next().is_some() { return Err(invalid()); }
        Ok(s)
    }

    fn uses(&self, column: &str) -> bool {
        sql::lexer::tokenize(&self.source).map_or(true,|tokens| tokens.iter().any(|t|
            matches!(&t.kind,sql::lexer::TokenKind::Word { text,.. } if text == column) ||
            self.source.get(t.start..t.end) == Some("*")))
    }
}

pub(super) fn columns(plan: &query::Plan, names: &[sql::Ident]) -> Result<Vec<ColumnDef>,SqlError> {
    if names.len() > plan.targets.len() {
        return Err(SqlError::new("42601","CREATE VIEW specifies more column names than columns".to_string()));
    }
    if plan.targets.len() > MAX_COLUMNS { return Err(SqlError::new("54011","too many columns".to_string())); }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (i,t) in plan.targets.iter().enumerate() {
        let name = names.get(i).map_or_else(|| t.name.clone(),|n| n.name.clone());
        if !seen.insert(name.clone()) { return Err(SqlError::new("42701",format!("column \"{}\" specified more than once",name))); }
        let ty = t.bound.ty;
        out.push(ColumnDef { domain:0,name,ty,dimensions: u16::from(ty.element().is_some()),not_null: false,
            max_length: usize::try_from(t.bound.typmod).ok().and_then(|n| n.checked_sub(4)),default: None });
    }
    Ok(out)
}

impl Engine {
    /// Each expansion adds native planner frames independently of SQL nesting.
    pub(super) fn expand(&self, v: &Definition) -> Result<query::Plan,SqlError> {
        let depth = self.view_depth.get();
        if depth >= 16 { return Err(SqlError::new("54001","stack depth limit exceeded".to_string())); }
        let s = v.query(self)?;
        self.view_depth.set(depth + 1);
        let plan = self.plan(&s,None,None);
        self.view_depth.set(depth);
        plan
    }

    pub(super) fn create_view(&mut self, v: &sql::View) -> Result<QueryResult,SqlError> {
        let schema = if v.temporary { self.temp_schema(&v.name)? } else { self.creation_schema(&v.name)? };
        let name = &v.name.name;
        let old = self.tables.get(&namespace::key(schema,name)).cloned();
        if self.relation_exists(schema,name) {
            let msg = format!("relation \"{}\" already exists",name);
            if v.skip { return Ok(QueryResult::command("CREATE MATERIALIZED VIEW".to_string())
                .with_notice("NOTICE",SqlError::new("42P07",format!("{}, skipping",msg)))); }
            if !v.replace { return Err(SqlError::new("42P07",msg)); }
            if old.as_ref().map(Table::kind) != Some("view") { return Err(SqlError::new("42809",format!("\"{}\" is not a view",name))); }
        }
        let plan = self.plan(&v.query,None,None)?;
        let cols = columns(&plan,&v.columns)?;
        if !v.check.is_empty() {
            if let Some(reason) = plan.read_only() {
                return Err(SqlError::new("0A000","WITH CHECK OPTION is supported only on automatically updatable views".to_string())
                    .with_detail(reason.to_string()));
            }
        }
        let mut dependencies = Vec::new();
        let mut s = (*v.query).clone();
        for r in references(&mut s) {
            let t = self.lookup(&r.name)?;
            if schema != temporary::TEMP && t.schema == temporary::TEMP {
                return Err(SqlError::new("0A000","permanent views cannot reference temporary relations".to_string()));
            }
            dependencies.push(t.oid);
        }
        let mut table = if let Some(t) = old {
            if t.columns.len() > cols.len() { return Err(SqlError::new("42P16","cannot drop columns from view".to_string())); }
            for (a,b) in t.columns.iter().zip(&cols) {
                if a.name != b.name { return Err(SqlError::new("42P16",format!("cannot change name of view column \"{}\" to \"{}\"",a.name,b.name))); }
                if a.ty != b.ty || a.max_length != b.max_length {
                    return Err(SqlError::new("42P16",format!("cannot change data type of view column \"{}\" from {} to {}",a.name,a.type_display(),b.type_display())));
                }
            }
            let mut work = dependencies.clone();
            let mut seen = BTreeSet::new();
            while let Some(id) = work.pop() {
                if id == t.oid { return Err(SqlError::new("42P17",format!("infinite recursion detected in rules for relation \"{}\"",name))); }
                if seen.insert(id) {
                    if let Some(d) = self.tables.values().find(|x| x.oid == id).and_then(|x| x.view.as_ref()) {
                        work.extend(d.dependencies.iter().copied());
                    }
                }
            }
            t
        } else {
            let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
            let oid = if schema == temporary::TEMP { tx.temp.create()? } else { tx.create_relation()? };
            Table { name: name.clone(),schema,owner: self.settings.user.clone(),oid,view: None,columns: Vec::new(),
                key_name: None,comments: BTreeMap::new(),primary_key: Vec::new(),indexes: Vec::new() }
        };
        table.columns = cols;
        table.view = Some(Definition { source: v.source.clone(),dependencies,check: v.check.clone(),
            materialized: v.materialized,populated: v.populated });
        let tag = if v.materialized && v.populated {
            format!("SELECT {}",self.populate(&table,&plan)?)
        } else if v.materialized { "CREATE MATERIALIZED VIEW".to_string() } else { "CREATE VIEW".to_string() };
        table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(table.key(),table);
        Ok(QueryResult::command(tag))
    }

    pub(super) fn populate(&mut self, table: &Table, plan: &query::Plan) -> Result<usize,SqlError> {
        let rows = plan.execute(&Execution::new(self),&[])?;
        let count = rows.len();
        for row in rows {
            self.check_cancel()?;
            table.insert(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?,&self.settings,row)?;
        }
        Ok(count)
    }

    pub(super) fn refresh_view(&mut self, name: &QualifiedName, concurrent: bool, data: bool) -> Result<QueryResult,SqlError> {
        let mut table = self.ddl_table(name)?.clone();
        let v = table.view.as_mut().filter(|v| v.materialized)
            .ok_or_else(|| SqlError::new("42809",format!("\"{}\" is not a materialized view",name.name)))?;
        if concurrent && !v.populated {
            return Err(SqlError::new("0A000","CONCURRENTLY cannot be used when the materialized view is not populated".to_string()));
        }
        if concurrent && !data {
            return Err(SqlError::new("42601","CONCURRENTLY and WITH NO DATA options cannot be used together".to_string()));
        }
        if concurrent && !table.indexes.iter().any(|x| x.spec.unique) {
            return Err(SqlError::new("55000",format!("cannot refresh materialized view \"{}.{}\" concurrently",self.space_name(table.schema),table.name)));
        }
        v.populated = data;
        let plan = self.expand(v)?;
        let old = table.scan(&self.tx()?,self.cancel.as_deref())?;
        for (tid,row) in old {
            self.check_cancel()?;
            table.delete(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?,&self.settings,tid,&row)?;
        }
        if data { self.populate(&table,&plan)?; }
        table.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
        self.tables.insert(table.key(),table);
        Ok(QueryResult::command("REFRESH MATERIALIZED VIEW".to_string()))
    }

    pub(super) fn alter_view(&mut self, n: &QualifiedName, a: &sql::Alter) -> Result<QueryResult,SqlError> {
        if self.ddl_table(n)?.kind() != "view" { return Err(SqlError::new("42809",format!("\"{}\" is not a view",n.name))); }
        if !matches!(a,sql::Alter::RenameRelation(_) | sql::Alter::Rename(..) | sql::Alter::SetSchema(_)) {
            return Err(SqlError::new("42809","operation not supported on views".to_string()));
        }
        self.alter(n,a)?;
        Ok(QueryResult::command("ALTER VIEW".to_string()))
    }

    /// Discover transitive dependencies iteratively, including chains of views.
    pub(super) fn dependents(&mut self, t: &Table, col: Option<&str>, cascade: bool, result: &mut QueryResult) -> Result<(),SqlError> {
        let root = match col {
            Some(c) => format!("column {} of table {}",c,t.name),
            None => format!("{} {}",t.kind(),t.name),
        };
        let mut work = vec![(t.oid,root.clone())];
        let mut seen = BTreeSet::new();
        let mut victims = Vec::new();
        let mut details = Vec::new();
        while let Some((id,parent)) = work.pop() {
            let mut children = Vec::new();
            for x in self.tables.values() {
                if let Some(v) = &x.view {
                    if !v.dependencies.contains(&id) || (id == t.oid && col.map_or(false,|c| !v.uses(c))) { continue; }
                    if seen.insert(x.oid) { children.push((x.oid,x.key(),format!("{} {}",x.kind(),x.name))); }
                }
            }
            children.sort_by(|a,b| a.0.cmp(&b.0));
            for (oid,key,label) in children {
                details.push(format!("{} depends on {}",label,parent));
                victims.push((key,label.clone()));
                work.push((oid,label));
            }
        }
        if victims.is_empty() { return Ok(()); }
        if !cascade {
            return Err(SqlError::new("2BP01",format!("cannot drop {} because other objects depend on it",root)).with_detail(details.join("\n")));
        }
        let notices: Vec<_> = victims.iter().map(|(_,label)| format!("drop cascades to {}",label)).collect();
        let error = if let [msg] = notices.as_slice() { SqlError::new("00000",msg.clone()) }
            else { SqlError::new("00000",format!("drop cascades to {} other objects",notices.len())).with_detail(notices.join("\n")) };
        result.notices.push(Notice { severity:"NOTICE",error });
        for (key,_) in victims {
            let table = self.tables.remove(&key).ok_or_else(invalid)?;
            self.remove_triggers(table.oid,None)?;
            let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
            for index in table.indexes { tx.drop_relation(index.oid)?; }
            tx.catalog_delete(table.oid)?;
            tx.drop_relation(table.oid)?;
        }
        Ok(())
    }
}

/// Keep the original tuple locator through all projections. CHECK OPTION
/// runs in the input namespace of each view, including hidden columns.
pub(super) struct Route {
    pub base: Box<trigger::Events>,
    oid: u32,
    layers: Vec<(String,query::Plan,bool)>,
    mapping: Vec<usize>,
    defaults: Vec<Bound>,
}

impl Engine {
    pub(super) fn route(&mut self, mut table: Table, op: &'static str, cols: &[String]) -> Result<Route,SqlError> {
        let mut layers = Vec::new();
        let mut cascade = false;
        let mut mapping: Vec<_> = (0..table.columns.len()).collect();
        let mut changed = cols.to_vec();
        while let Some(v) = &table.view {
            if v.materialized {
                return Err(SqlError::new("42809",format!("cannot change materialized view \"{}\"",table.name)));
            }
            if layers.len() >= 16 { return Err(invalid()); }
            let plan = self.expand(v)?;
            let reject = |reason: &str| SqlError::new("55000",format!("cannot {} view \"{}\"",
                match op { "INSERT" => "insert into", "DELETE" => "delete from", _ => "update" },table.name)).with_detail(reason.to_string());
            if let Some(reason) = plan.read_only() { return Err(reject(reason)); }
            let base = match v.dependencies.as_slice() {
                [id] => self.trigger_table(*id)?.clone(),
                _ => return Err(reject("Views that do not select from a single table or view are not automatically updatable.")),
            };
            let slot = |i: usize| match plan.targets.get(i).map(|t| &t.bound.kind) {
                Some(Kind::Column(n)) => Ok(*n),
                _ => Err(reject("View columns that are not columns of their base relation are not updatable.")),
            };
            for i in &mut mapping { *i = slot(*i)?; }
            for c in &mut changed {
                let i = slot(table.column_index(c).ok_or_else(invalid)?)?;
                *c = base.columns.get(i).ok_or_else(invalid)?.name.clone();
            }
            cascade |= v.check == "CASCADED";
            layers.push((table.name.clone(),plan,cascade || v.check == "LOCAL"));
            table = base;
        }
        let defaults = table.columns.iter().map(bind_default).collect::<Result<Vec<_>,_>>()?;
        let name = QualifiedName { schema: Some(self.space_name(table.schema).to_string()),name: table.name,position: 0 };
        let base = Box::new(self.events(&name,op,&changed,&[])?);
        Ok(Route { base,oid: table.oid,layers,mapping,defaults })
    }

    pub(super) fn change_view(&mut self, mut events: trigger::Events, filter: &Option<Bound>, assignments: Option<&[(usize,Bound)]>)
        -> Result<QueryResult,SqlError> {
        let mut pending = Vec::new();
        for (tid,old) in events.view_rows(self)? {
            let engine = Execution::new(self);
            if let Some(f) = filter {
                if !is_true(&eval(&engine,f,&old,&[])?) { continue; }
            }
            let mut new = None;
            if let Some(changes) = assignments {
                let mut row = old.clone();
                for (i,b) in changes { *row.get_mut(*i).ok_or_else(invalid)? = eval(&engine,b,&old,&[])?; }
                new = Some(row);
            }
            pending.push((tid,old,new));
        }
        for (tid,old,new) in pending { events.write(self,tid,Some(old),new)?; }
        events.finish(self)
    }
}

impl Route {
    fn project(&self, db: &Engine, mut row: Row, writing: bool) -> Result<Option<Row>,SqlError> {
        let exec = Execution::new(db);
        for (name,plan,check) in self.layers.iter().rev() {
            let projected = plan.targets.iter().map(|t| eval(&exec,&t.bound,&row,&[])).collect::<Result<Row,_>>()?;
            if !writing || *check {
                if let Some(f) = &plan.filter {
                    if !is_true(&eval(&exec,f,&row,&[])?) {
                        if !writing { return Ok(None); }
                        let detail: Vec<_> = projected.iter().map(display).collect();
                        return Err(SqlError::new("44000",format!("new row violates check option for view \"{}\"",name))
                            .with_detail(format!("Failing row contains ({}).",detail.join(", "))));
                    }
                }
            }
            row = projected;
        }
        Ok(Some(row))
    }

    pub fn rows(&self, db: &Engine) -> Result<Vec<(Option<store::Tid>,Row)>,SqlError> {
        let mut rows = Vec::new();
        for (tid,row) in db.trigger_table(self.oid)?.scan(&db.tx()?,db.cancel.as_deref())? {
            if let Some(r) = self.project(db,row,false)? { rows.push((Some(tid),r)); }
        }
        Ok(rows)
    }

    pub fn apply(&mut self, db: &mut Engine, tid: Option<store::Tid>, new: Option<&Row>) -> Result<bool,SqlError> {
        let old = match tid { Some(id) => db.tx()?.get(self.oid,id)?, None => None };
        let mut replacement = None;
        if let Some(values) = new {
            let mut row = match &old {
                Some(r) => r.clone(),
                None => self.defaults.iter().map(|b| eval(&Execution::new(db),b,&[],&[])).collect::<Result<Row,_>>()?,
            };
            for (&i,v) in self.mapping.iter().zip(values) { *row.get_mut(i).ok_or_else(invalid)? = v.clone(); }
            self.project(db,row.clone(),true)?;
            replacement = Some(row);
        }
        self.base.write(db,tid,old,replacement)
    }
}

impl Engine {
    pub(super) fn view_sql(&self, t: &Table, pretty: bool) -> String {
        match &t.view {
            Some(v) => self.deparse(t,v,pretty).unwrap_or_else(|| format!("{};",v.source)),
            None => String::new(),
        }
    }

    /// PostgreSQL's one-relation form elides table qualifiers. Preserve the
    /// defining SQL when the expression printer cannot represent the query.
    fn deparse(&self, t: &Table, v: &Definition, pretty: bool) -> Option<String> {
        use system::{quote,expression};
        let s = v.query(self).ok()?;
        if s.from.len() > 1 || s.set.is_some() || !s.ctes.is_empty() || s.distinct.is_some() ||
            !s.group_by.is_empty() || s.having.is_some() || s.limit.is_some() || s.offset.is_some() || !s.order_by.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        let mut from = String::new();
        let mut base = None;
        if let Some(f) = s.from.first() {
            if !f.joins.is_empty() || f.first.function.is_some() || f.first.derived.is_some() { return None; }
            let b = self.lookup(&f.first.name).ok()?;
            base = Some(b);
            let schema = if self.visible(b.oid) { String::new() } else { format!("{}.",quote(self.space_name(b.schema))) };
            from = format!("\n   FROM {}{}",schema,quote(&b.name));
            if let Some(alias) = &f.first.alias { from.push_str(&format!(" {}",quote(alias))); }
        }
        for item in &s.items {
            match item {
                SelectItem::Expr { expr,.. } => {
                    let mut sql = expression(expr)?;
                    let name = &t.columns.get(parts.len())?.name;
                    if column_name(expr) != *name { sql.push_str(&format!(" AS {}",quote(name))); }
                    parts.push(sql);
                }
                _ => for c in &base?.columns {
                    let name = &t.columns.get(parts.len())?.name;
                    let mut sql = quote(&c.name);
                    if *name != c.name { sql.push_str(&format!(" AS {}",quote(name))); }
                    parts.push(sql);
                }
            }
        }
        if let Some(filter) = &s.filter {
            let sql = expression(filter)?;
            let body = if pretty { sql.strip_prefix('(').and_then(|s| s.strip_suffix(')')).unwrap_or(&sql) } else { &sql };
            from.push_str(&format!("\n  WHERE {}",body));
        }
        Some(format!(" SELECT {}{};",parts.join(",\n    "),from))
    }
}
