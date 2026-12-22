//! A view pins FROM entries to relation OIDs. Rebind the stored SQL on
//! expansion so heap/index selection uses the transaction's current catalog.
use super::*;

#[derive(Clone)]
pub(crate) struct Definition {
    pub materialized: bool,
    pub invoker: bool,
    pub populated: bool,
    pub source: String,
    pub check: String,
    pub dependencies: Vec<u32>,
    pub calls: Vec<u32>,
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

/// Pin subqueries too. Otherwise a caller's search_path could substitute
/// a different table to be read with the view owner's privileges. Keep the
/// direct inputs first so old definitions retain their original ordering.
fn window_exprs<'a>(w:&'a mut sql::Window, out:&mut Vec<&'a mut sql::Expr>) {
    out.extend(w.partition.iter_mut());
    out.extend(w.order.iter_mut().map(|o| &mut o.expr));
    if let Some(f)=&mut w.frame {
        for edge in [&mut f.start,&mut f.end] {
            if let sql::Edge::Before(Some(e)) | sql::Edge::After(Some(e)) = edge { out.push(e); }
        }
    }
}

pub(super) fn references(query:&mut Select) -> Vec<&mut sql::TableRef> {
    walk(query).0.into_iter().map(|(_,r)| r).collect()
}

/// FROM entries plus every multi-part column qualifier (`schema.table.col`,
/// `schema.table.*`), so a rename can keep the qualified spellings working.
/// Each entry carries the number of its SELECT, telling FROM lists apart.
fn walk(query:&mut Select) -> (Vec<(usize,&mut sql::TableRef)>,Vec<&mut String>) {
    let mut out=Vec::new();
    let mut qualifiers=Vec::new();
    let mut pending=vec![(query,BTreeSet::<String>::new())];
    let mut level=0usize;
    while let Some((s,mut names))=pending.pop() {
        level=level.saturating_add(1);
        for c in &mut s.ctes {
            if c.recursive { names.insert(c.name.name.clone()); }
            pending.push((&mut *c.query,names.clone()));
            names.insert(c.name.name.clone());
        }
        if let Some(set)=&mut s.set {
            let sql::Compound { left,right,.. }=&mut **set;
            pending.push((left,names.clone()));
            pending.push((right,names.clone()));
        }
        let mut expressions=Vec::new();
        for f in &mut s.from {
            let mut inputs=vec![&mut f.first];
            for j in &mut f.joins {
                inputs.push(&mut j.table);
                if let sql::JoinCondition::On(e)=&mut j.condition { expressions.push(e); }
            }
            for r in inputs {
                if r.derived.is_some() {
                    if let Some(q)=&mut r.derived { pending.push((&mut **q,names.clone())); }
                } else if r.function.is_some() {
                    if let Some((e,_))=&mut r.function { expressions.push(e); }
                    expressions.extend(r.rows_from.iter_mut());
                } else if r.name.schema.is_some() || !names.contains(&r.name.name) { out.push((level,r)); }
            }
        }
        for item in &mut s.items {
            match item {
                SelectItem::Expr { expr,.. } => expressions.push(expr),
                SelectItem::TableWildcard { table,.. } if table.contains('\0') => qualifiers.push(table),
                _ => {}
            }
        }
        for (_,w) in &mut s.windows { window_exprs(w,&mut expressions); }
        expressions.extend(s.filter.iter_mut());
        expressions.extend(s.having.iter_mut());
        expressions.extend(s.group_by.iter_mut());
        expressions.extend(s.order_by.iter_mut().map(|o|&mut o.expr));
        expressions.extend(s.distinct.iter_mut().flatten());
        expressions.extend(s.limit.iter_mut());
        expressions.extend(s.offset.iter_mut());
        while let Some(e)=expressions.pop() {
            if matches!(&e.kind, sql::ExprKind::Column { .. }) {
                if let sql::ExprKind::Column { table: Some(t),.. }=&mut e.kind {
                    if t.contains('\0') { qualifiers.push(t); }
                }
                continue;
            }
            let mut subs=Vec::new();
            children(e,&mut expressions,&mut subs);
            for q in subs { pending.push((q,names.clone())); }
        }
    }
    (out,qualifiers)
}

/// Shared iterative traversal for view dependencies and stored scalar
/// expressions. Scalar binders reject all subqueries independently.
pub(super) fn children<'a>(e:&'a mut sql::Expr, expressions:&mut Vec<&'a mut sql::Expr>, subqueries:&mut Vec<&'a mut Select>) {
    use sql::ExprKind::*;
    match &mut e.kind {
        Scalar(q)|Exists(q)|ArrayQuery(q) => subqueries.push(&mut **q),
        Quantified { operand,query,.. } => {
            subqueries.push(&mut **query);
            expressions.push(operand);
        }
        Binary { left,right,.. }|IsDistinctFrom { left,right,.. } => {
            expressions.push(left); expressions.push(right);
        }
        Unary { operand,.. }|IsNull { operand,.. }|IsBool { operand,.. }|Cast { operand,.. } => expressions.push(operand),
        Between { operand,low,high,.. } => {
            expressions.push(operand); expressions.push(low); expressions.push(high);
        }
        InList { operand,list,.. } => { expressions.push(operand); expressions.extend(list.iter_mut()); }
        Like { operand,pattern,escape,.. } => {
            expressions.push(operand); expressions.push(pattern);
            if let Some(x)=escape { expressions.push(x); }
        }
        Modified(e,opts) => {
            expressions.push(e);
            let sql::Options { filter, order, over,.. } = &mut **opts;
            expressions.extend(filter.iter_mut());
            expressions.extend(order.iter_mut().map(|o| &mut o.expr));
            if let Some(w)=over { window_exprs(w,expressions); }
        }
        Function { args,.. } => expressions.extend(args.iter_mut()),
        Case { operand,whens,else_result } => {
            if let Some(x)=operand { expressions.push(x); }
            if let Some(x)=else_result { expressions.push(x); }
            for w in whens { expressions.push(&mut w.condition); expressions.push(&mut w.result); }
        }
        Param(_)|Null|Bool(_)|Number(_)|String(_)|Default|Column { .. } => {}
    }
}

/// Old views recorded just user routine OIDs. A leading zero introduces
/// a complete list, including builtin calls (zero), types and reg* literals.
/// Nesting creates a separate frame, so expanding another view cannot
/// consume this definition's bindings.
pub(super) struct Bindings {
    expected: Option<Vec<u32>>,
    seen: Vec<u32>,
    legacy: bool,
    pub arguments: bool,
}

impl Definition {
    pub fn query(&self, db: &Engine) -> Result<Select,SqlError> {
        let mut s = match sql::parse(&self.source)?.pop() {
            Some(Statement::Select(s)) => s,
            _ => return Err(invalid()),
        };
        let mut ids = self.dependencies.iter();
        let (refs,qualifiers) = walk(&mut s);
        // Unaliased relations sharing a name in one FROM list (`public.t, s.t`)
        // are told apart only by schema.
        let plain: Vec<(usize,String)> = refs.iter().filter(|(_,r)| r.alias.is_none())
            .map(|(level,r)| (*level,r.name.name.clone())).collect();
        let twin = |level: usize, name: &str| plain.iter().filter(|(l,n)| *l == level && n == name).count() > 1;
        // A renamed or moved relation keeps its original spelling as an
        // alias, and qualified column references name that alias. A twin
        // cannot take an alias without clashing with its sibling, so its
        // qualified references follow the new schema and name instead.
        let mut moved: Vec<(Option<String>,String,String)> = Vec::new();
        for (level,r) in refs {
            let id = ids.next().ok_or_else(invalid)?;
            let t = db.tables.values().chain(db.virtuals.values()).find(|t| t.oid == *id).ok_or_else(invalid)?;
            let space = db.space_name(t.schema).to_string();
            let changed = r.name.name != t.name || r.name.schema.as_ref().map_or(false,|s| *s != space);
            if changed && r.alias.is_none() {
                if twin(level,&r.name.name) {
                    let old = r.name.schema.clone().unwrap_or_else(|| space.clone());
                    moved.push((Some(old),r.name.name.clone(),format!("{}\0{}",space,t.name)));
                } else {
                    moved.push((r.name.schema.clone(),r.name.name.clone(),r.name.name.clone()));
                    r.alias = Some(r.name.name.clone());
                }
            }
            r.name.name = t.name.clone();
            r.name.schema = Some(space);
        }
        if ids.next().is_some() { return Err(invalid()); }
        for q in qualifiers {
            let mut parts = q.rsplit('\0');
            let name = parts.next().unwrap_or("").to_string();
            let schema = parts.next().map(|s| s.to_string());
            // An exact schema match first, then a relation spelled without one.
            let exact = moved.iter().find(|(s,n,_)| *n == name && s.is_some() && *s == schema);
            let found = exact.or_else(|| moved.iter().find(|(s,n,_)| *n == name && s.is_none()));
            if let Some((_,_,spelling)) = found { *q = spelling.clone(); }
        }
        Ok(s)
    }

    pub(super) fn uses(&self, column: &str) -> bool {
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
        out.push(ColumnDef { generated:None, identity:None,small:false,domain:0,name,ty,dimensions: u16::from(ty.element().is_some()),not_null: false,
            max_length: usize::try_from(t.bound.typmod).ok().and_then(|n| n.checked_sub(4)),default: None });
    }
    Ok(out)
}

impl Engine {
    /// Only relation checks change principal. SQL expressions, user
    /// functions and triggers still see the execution identity.
    pub(super) fn relation_role(&self) -> u32 {
        self.view_role.get().unwrap_or_else(|| self.uid())
    }

    pub(super) fn view_principal(&self,id:u32,v:&Definition) -> Result<u32,SqlError> {
        let role=if v.invoker { self.uid() } else { self.owner_id(id) };
        if role==0 || !self.sec().roles.contains_key(&role) {
            return Err(roles::denied("view owner is unavailable".to_string()));
        }
        Ok(role)
    }

    pub(super) fn stored<T>(&self,expected:Option<&[u32]>,bind:impl FnOnce() -> Result<T,SqlError>)
        -> Result<(T,Vec<u32>),SqlError> {
        let saved=self.begin_bindings(expected,false)?;
        self.end_bindings(saved,bind())
    }

    pub(super) fn begin_bindings(&self,expected:Option<&[u32]>,arguments:bool) -> Result<Option<Bindings>,SqlError> {
        let legacy=expected.map_or(false,|ids|ids.first()!=Some(&0));
        let frame=Bindings { arguments,expected:expected.map(|v|v.to_vec()),seen:if legacy { Vec::new() } else { vec![0] },legacy };
        Ok(self.bindings.try_borrow_mut().map_err(|_|invalid())?.replace(frame))
    }

    pub(super) fn end_bindings<T>(&self,saved:Option<Bindings>,result:Result<T,SqlError>) -> Result<(T,Vec<u32>),SqlError> {
        let frame=std::mem::replace(&mut *self.bindings.try_borrow_mut().map_err(|_|invalid())?,saved)
            .ok_or_else(invalid)?;
        let value=result?;
        if frame.expected.as_deref().map_or(false,|ids|ids!=frame.seen.as_slice()) {
            return Err(roles::denied("stored expression resolution changed".to_string()));
        }
        Ok((value,frame.seen))
    }

    pub(super) fn pinned(&self) -> Result<Option<u32>,SqlError> {
        let slot=self.bindings.try_borrow().map_err(|_|invalid())?;
        if let Some(b)=slot.as_ref() {
            if !b.legacy {
                if let Some(ids)=&b.expected {
                    return Ok(Some(*ids.get(b.seen.len()).ok_or_else(invalid)?));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn record_binding(&self,oid:u32,user:bool) -> Result<(),SqlError> {
        if let Some(b)=self.bindings.try_borrow_mut().map_err(|_|invalid())?.as_mut() {
            if user || !b.legacy { b.seen.push(oid); }
        }
        Ok(())
    }

    fn view_plan(&self,s:&Select,role:Option<u32>,expected:Option<&[u32]>,target:Option<&Table>)
        -> Result<(query::Plan,Vec<u32>),SqlError> {
        let previous=self.view_role.replace(role);
        let bind=||self.stored(expected,||match target {
            Some(t) => self.target_plan(s,t,true),
            None => self.plan(s,None,None),
        });
        // A view inside the one being defined has its own source.
        let result=if expected.is_some() { self.noting(false,bind).map(|(v,_)|v) } else { bind() };
        self.view_role.set(previous);
        result
    }

    /// Each expansion adds native planner frames independently of SQL nesting.
    pub(super) fn expand(&self, id:u32, v: &Definition) -> Result<query::Plan,SqlError> {
        let depth = self.view_depth.get();
        if depth >= 16 { return Err(SqlError::new("54001","stack depth limit exceeded".to_string())); }
        let s = v.query(self)?;
        let who=self.view_principal(id,v)?;
        self.view_depth.set(depth + 1);
        let plan = self.view_plan(&s,Some(who),Some(&v.calls),None);
        self.view_depth.set(depth);
        plan.map(|(p,_)|p)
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
            if let Some(t)=&old { self.require_owner(t.oid,"view",name)?; }
            if old.as_ref().map(Table::kind) != Some("view") { return Err(SqlError::new("42809",format!("\"{}\" is not a view",name))); }
        }
        // Unexecuted definitions need schema access and column metadata.
        // Never execute the resulting unchecked plan. A populated snapshot
        // takes the normal query path even at creation.
        let populate=v.materialized && v.populated;
        self.defining_view.set(!populate);
        let bound=self.noting(true,||self.view_plan(&v.query,None,None,None));
        self.defining_view.set(false);
        let ((plan,calls),literals)=bound?;
        let cols = columns(&plan,&v.columns)?;
        for c in &cols { self.type_usage(c.ty,c.domain)?; }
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
            self.initial_acl(oid,"table",schema,self.uid())?;
            Table { unlogged:false, generated:Vec::new(), rules:Vec::new(),name: name.clone(),schema,owner: self.sec().name(self.uid()).to_string(),oid,view: None,columns: Vec::new(),
                key_name: None,comments: BTreeMap::new(),primary_key: Vec::new(),indexes: Vec::new() }
        };
        table.columns = cols;
        self.defining_view.set(true);
        let source=self.settle_view(&v.source,literals,|s|self.view_plan(s,None,None,None).map(|_|()));
        self.defining_view.set(false);
        table.view = Some(Definition { source: source?,dependencies,calls,check: v.check.clone(),
            materialized: v.materialized,invoker: v.invoker,populated: v.populated });
        let tag = if populate {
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
            let row = table.keyed(self,&row)?;
            table.insert(self.batch.try_borrow_mut().map_err(|_|no_transaction())?.as_mut().ok_or_else(no_transaction)?,self,&row,&Visibility::default())?;
        }
        Ok(count)
    }

    pub(super) fn refresh_view(&mut self, name: &QualifiedName, concurrent: bool, data: bool) -> Result<QueryResult,SqlError> {
        let table = self.ddl_table(name)?.clone();
        if !self.sec().has(self.uid(),self.owner_id(table.oid),"usage") {
            return Err(roles::denied(format!("permission denied for materialized view {}",table.name)));
        }
        let owner=self.owner_id(table.oid);
        if owner==0 { return Err(roles::denied("materialized view owner is unavailable".to_string())); }
        let saved=self.settings.clone();
        let [login,session,_]=saved.identities;
        self.settings.identities=[login,session,owner];
        self.settings.user=self.sec().name(owner).to_string();
        self.settings.restricted=true;
        // Never allow the invoker to supply a routine via search_path.
        let result=self.settings.run("set","search_path",Some("pg_catalog, pg_temp"))
            .and_then(|_|self.refresh_as_owner(table,name,concurrent,data));
        self.settings=saved;
        result
    }

    fn refresh_as_owner(&mut self, mut table:Table, name:&QualifiedName, concurrent:bool, data:bool) -> Result<QueryResult,SqlError> {
        let v = table.view.as_mut().filter(|v| v.materialized)
            .ok_or_else(|| SqlError::new("42809",format!("\"{}\" is not a materialized view",name.name)))?;
        if concurrent && !v.populated {
            return Err(SqlError::new("0A000","CONCURRENTLY cannot be used when the materialized view is not populated".to_string()));
        }
        if concurrent && !data {
            return Err(SqlError::new("42601","CONCURRENTLY and WITH NO DATA options cannot be used together".to_string()));
        }
        if concurrent && !table.indexes.iter().any(|x| x.spec.unique && x.eligible()) {
            return Err(SqlError::new("55000",format!("cannot refresh materialized view \"{}.{}\" concurrently",self.space_name(table.schema),table.name)));
        }
        v.populated = data;
        let plan = if data { Some(self.expand(table.oid,v)?) } else { None };
        let old = table.scan(&self.tx()?,self.cancel.as_deref())?;
        for (tid,row) in old {
            self.check_cancel()?;
            let row = table.keyed(self,&row)?;
            table.delete(self.batch.try_borrow_mut().map_err(|_|no_transaction())?.as_mut().ok_or_else(no_transaction)?,self,tid,&row)?;
        }
        if let Some(plan)=plan { self.populate(&table,&plan)?; }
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

    /// The views that read the relation `id` (or one of its columns),
    /// transitively: each view, its label and the label of what it reads.
    pub(super) fn view_dependents(&self, id: u32, label: String, col: Option<&str>) -> Vec<(u32,String,String)> {
        let mut work = vec![(id,label)];
        let mut seen = BTreeSet::new();
        let mut found = Vec::new();
        while let Some((from,parent)) = work.pop() {
            let mut children = Vec::new();
            for x in self.tables.values() {
                if let Some(v) = &x.view {
                    if !v.dependencies.contains(&from) || (from == id && col.map_or(false,|c| !v.uses(c))) { continue; }
                    if seen.insert(x.oid) { children.push((x.oid,format!("{} {}",x.kind(),x.name))); }
                }
            }
            children.sort_by(|a,b| a.0.cmp(&b.0));
            for (oid,label) in children {
                found.push((oid,label.clone(),parent.clone()));
                work.push((oid,label));
            }
        }
        found
    }

    /// Report the views that read `t` to `out` and, with CASCADE, drop them.
    pub(super) fn dependents(&mut self, t: &Table, col: Option<&str>, cascade: bool, gone: &sequence::Gone,
                             out: &mut Cascade) -> Result<(),SqlError> {
        let root = match col {
            Some(c) => format!("column {} of table {}",c,t.name),
            None => format!("{} {}",t.kind(),t.name),
        };
        // The policies that read the column itself are the caller's to find.
        let mut relations = if col.is_some() { Vec::new() } else { vec![(t.oid,root.clone())] };
        for (oid,label,parent) in self.view_dependents(t.oid,root,col) {
            if gone.objects.contains(&oid) { continue; }
            relations.push((oid,label.clone()));
            out.add_at(oid,label,&parent);
            if cascade { self.drop_view(oid)?; }
        }
        for (id,label,parent) in self.policy_dependents(&relations) {
            let Some(p) = self.sec().policies.get(&id) else { continue; };
            if gone.objects.contains(&p.table) { continue; }
            out.add_at(id,label,&parent);
            if cascade { self.remove_policy(id)?; }
        }
        Ok(())
    }

    /// Remove one view's catalog entry and storage, if it's still there.
    pub(super) fn drop_view(&mut self, oid: u32) -> Result<(),SqlError> {
        let Some(key) = self.tables.values().find(|t| t.oid == oid).map(Table::key) else { return Ok(()); };
        let table = self.tables.remove(&key).ok_or_else(invalid)?;
        self.remove_acl(table.oid)?;
        self.remove_triggers(table.oid,None)?;
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let index_ids: Vec<u32> = table.indexes.iter().map(|i| i.oid).collect();
        for index in table.indexes { tx.drop_relation(index.oid)?; }
        tx.catalog_delete(table.oid)?;
        tx.drop_relation(table.oid)?;
        self.forget_statistics(table.oid,&index_ids)?;
        Ok(())
    }
}

/// The objects a drop finds depending on what it names.
#[derive(Default)]
pub(super) struct Cascade {
    /// Creation order, label and detail line.
    items: Vec<(u32,String,String)>,
}

impl Cascade {
    /// Record `label`, which depends on `on`. An object is listed once.
    pub fn add(&mut self, label: String, on: &str) { self.add_at(0,label,on); }

    /// `add`, for an object that `sort` places by its OID.
    pub fn add_at(&mut self, oid: u32, label: String, on: &str) {
        if self.items.iter().any(|(_,l,_)| *l == label) { return; }
        let detail = format!("{} depends on {}",label,on);
        self.items.push((oid,label,detail));
    }

    pub fn sort(&mut self) { self.items.sort_by_key(|item| item.0); }

    pub fn append(&mut self, other: Cascade) {
        for item in other.items {
            if !self.items.iter().any(|(_,l,_)| *l == item.1) { self.items.push(item); }
        }
    }

    /// The error of RESTRICT, or the one notice of CASCADE. `root` names the
    /// single object being dropped; several have no name.
    pub fn finish(self, cascade: bool, root: Option<&str>, result: &mut QueryResult) -> Result<(),SqlError> {
        if self.items.is_empty() { return Ok(()); }
        if !cascade {
            let message = match root {
                Some(root) => format!("cannot drop {} because other objects depend on it",root),
                None => "cannot drop desired object(s) because other objects depend on them".to_string(),
            };
            let details: Vec<&str> = self.items.iter().map(|item| item.2.as_str()).collect();
            let mut e = SqlError::new("2BP01",message).with_detail(details.join("\n"));
            e.hint = Some("Use DROP ... CASCADE to drop the dependent objects too.".to_string());
            return Err(e);
        }
        let notices: Vec<_> = self.items.iter().map(|item| format!("drop cascades to {}",item.1)).collect();
        let error = if let [msg] = notices.as_slice() { SqlError::new("00000",msg.clone()) }
            else { SqlError::new("00000",format!("drop cascades to {} other objects",notices.len())).with_detail(notices.join("\n")) };
        result.notices.push(Notice { severity:"NOTICE",error });
        Ok(())
    }
}

/// Keep the original tuple locator through all projections. CHECK OPTION
/// runs in the input namespace of each view, including hidden columns.
pub(super) struct Route {
    pub base: Box<trigger::Events>,
    oid: u32,
    pub projection: Projection,
    policies: Vec<policies::Filter>,
    pub mapping: Vec<usize>,
    written: BTreeSet<usize>,
    defaults: Vec<Bound>,
}

/// Validate and return the actual row after BEFORE triggers and RLS.
pub(super) struct Projection {
    layers: Vec<(u32,query::Plan,bool,Visibility)>,
    protected: bool,
}

impl Engine {
    /// Map an inference target without starting a trigger queue during
    /// Parse/Describe. The write route checks the principal at each layer.
    pub(super) fn arbiters<'a>(&'a self, mut table:&'a Table, mut keys:BTreeSet<usize>)
        -> Result<(&'a Table,BTreeSet<usize>),SqlError> {
        for _ in 0..16 {
            let Some(v)=&table.view else { break; };
            let [id]=v.dependencies.as_slice() else { break; };
            let s=v.query(self)?;
            let [item]=s.from.as_slice() else { break; };
            if !item.joins.is_empty() || item.first.derived.is_some() || !s.ctes.is_empty() { break; }
            let input=self.trigger_table(*id)?;
            let who=self.view_principal(table.oid,v)?;
            let plan=self.view_plan(&s,Some(who),Some(&v.calls),Some(input))?.0;
            keys=keys.iter().map(|&i|match plan.targets.get(i).map(|t|&t.bound.kind) {
                Some(Kind::Column(n))=>Ok(*n),
                _=>Err(SqlError::new("42P10","there is no unique or exclusion constraint matching the ON CONFLICT specification".to_string())),
            }).collect::<Result<_,_>>()?;
            table=input;
        }
        Ok((table,keys))
    }

    pub(super) fn route(&mut self, mut table: Table, op: &'static str, cols: &[String], mut selected:BTreeSet<usize>) -> Result<Route,SqlError> {
        let mut layers = Vec::new();
        let mut cascade = false;
        let mut mapping: Vec<_> = (0..table.columns.len()).collect();
        let written = cols.iter().filter_map(|n|table.column_index(n)).collect();
        let mut changed = cols.to_vec();
        let mut who=self.uid();
        while let Some(v) = &table.view {
            if v.materialized {
                return Err(SqlError::new("42809",format!("cannot change materialized view \"{}\"",table.name)));
            }
            if layers.len() >= 16 { return Err(invalid()); }
            who=self.view_principal(table.oid,v)?;
            let s=v.query(self)?;
            let plan = match (s.from.as_slice(),v.dependencies.as_slice()) {
                ([item],[id]) if item.joins.is_empty() && item.first.derived.is_none() &&
                    item.first.function.is_none() && s.ctes.is_empty() && s.set.is_none() => {
                    let input=self.trigger_table(*id)?;
                    self.view_plan(&s,Some(who),Some(&v.calls),Some(input))?.0
                }
                _ => self.expand(table.oid,v)?,
            };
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
            let visible=self.visibility(&table,&changed);
            for c in &mut changed {
                let i = slot(table.column_index(c).ok_or_else(invalid)?)?;
                *c = base.columns.get(i).ok_or_else(invalid)?.name.clone();
            }
            let slots = changed.iter().map(|name|base.column_index(name).ok_or_else(invalid)).collect::<Result<Vec<_>,_>>()?;
            self.table_right_as(who,&base,&op.to_ascii_lowercase(),&slots)?;
            selected=selected.iter().map(|&i|slot(i)).collect::<Result<_,_>>()?;
            if !selected.is_empty() {
                let read:Vec<_>=selected.iter().copied().collect();
                self.table_right_as(who,&base,"select",&read)?;
            }
            cascade |= v.check == "CASCADED";
            layers.push((table.oid,plan,cascade || v.check == "LOCAL",visible));
            table = base;
        }
        let defaults = table.columns.iter().map(|c| self.column_default(c)).collect::<Result<Vec<_>,_>>()?;
        let reads=!selected.is_empty();
        let mut policies=Vec::new();
        if op!="INSERT" {
            if let Some(f)=self.row_filter_as(&table,op,false,who)? { policies.push(f); }
            if reads {
                if let Some(f)=self.row_filter_as(&table,"select",false,who)? { policies.push(f); }
            }
        }
        let protected=self.protected_as(&table,who) || self.protected(&table);
        let base = Box::new(self.table_events(&table,op,&changed,None,who,selected)?);
        let projection=Projection { layers,protected };
        Ok(Route { base,oid: table.oid,projection,mapping,defaults,policies,written })
    }

}

impl Projection {
    pub fn project(&self, db: &Engine, mut row: Row, writing: bool) -> Result<Option<Row>,SqlError> {
        let exec = Execution::new(db);
        for (id,plan,check,visible) in self.layers.iter().rev() {
            let projected = plan.targets.iter().map(|t| eval(&exec,&t.bound,&row,&[])).collect::<Result<Row,_>>()?;
            if !writing || *check {
                if let Some(f) = &plan.filter {
                    if !is_true(&eval(&exec,f,&row,&[])?) {
                        if !writing { return Ok(None); }
                        let t=db.trigger_table(*id)?;
                        let error=SqlError::new("44000",format!("new row violates check option for view \"{}\"",t.name));
                        if self.protected { return Err(error); }
                        return Err(visible.failure(error,t,&projected));
                    }
                }
            }
            row = projected;
        }
        Ok(Some(row))
    }

}

impl Route {
    pub fn rows(&self, db: &Engine) -> Result<Vec<(Option<store::Tid>,Row)>,SqlError> {
        let mut rows = Vec::new();
        let stored = db.trigger_table(self.oid)?.scan(&db.tx()?,db.cancel.as_deref())?;
        'scan: for (tid,row) in stored {
            for f in &self.policies { if !f.passes(db,&row)? { continue 'scan; } }
            if let Some(r) = self.projection.project(db,row,false)? { rows.push((Some(tid),r)); }
        }
        Ok(rows)
    }

    /// Only omitted columns consume defaults. An omitted projected
    /// column may itself be backed by a serial or identity sequence.
    pub fn candidate(&self, db:&Engine, input:&[Value]) -> Result<Row,SqlError> {
        let mut row=Vec::new();
        for (i,b) in self.defaults.iter().enumerate() {
            let at=self.mapping.iter().enumerate().find(|(j,k)| **k==i && self.written.contains(j));
            row.push(match at {
                Some((j,_))=>input.get(j).ok_or_else(invalid)?.clone(),
                None=>eval(&Execution::new(db),b,&[],&[])?,
            });
        }
        Ok(row)
    }

    pub fn apply(&mut self, db: &mut Engine, tid: Option<store::Tid>, new: Option<&mut Row>) -> Result<bool,SqlError> {
        let old = match tid { Some(id) => db.tx()?.get(self.oid,id)?, None => None };
        let mut replacement = None;
        if let Some(values) = new.as_ref() {
            let mut row = match &old {
                Some(r) => r.clone(),
                None => self.candidate(db,values)?,
            };
            if old.is_some() {
                for (j,(&i,v)) in self.mapping.iter().zip(values.iter()).enumerate() {
                    if self.written.contains(&j) { *row.get_mut(i).ok_or_else(invalid)? = v.clone(); }
                }
            }
            replacement = Some(row);
        }
        self.base.write_checked(db,tid,old,replacement,&[],new.map(|out|(&self.projection,out)))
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
                    let mut sql = expression(self,expr)?;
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
            let sql = expression(self,filter)?;
            let body = if pretty { sql.strip_prefix('(').and_then(|s| s.strip_suffix(')')).unwrap_or(&sql) } else { &sql };
            from.push_str(&format!("\n  WHERE {}",body));
        }
        Some(format!(" SELECT {}{};",parts.join(",\n    "),from))
    }
}
