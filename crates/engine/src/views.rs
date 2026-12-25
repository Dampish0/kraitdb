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
    /// For each dependency, the names that its columns had before one was
    /// renamed or added: what the source calls them. Nothing where they
    /// haven't changed; no lists at all where none have.
    pub known: Known,
}

pub(super) type Known = Vec<Vec<String>>;

/// What an ALTER TABLE does to a column that stored definitions may use.
#[derive(Clone, Copy)]
pub(super) enum Change {
    /// A column gets a new name, or one is added at the end.
    Names,
    Drop(usize),
}

/// Follow a change of `table` in the names that a definition knows.
/// Returns whether the definition has to be saved.
pub(super) fn follow(table:&Table,dependencies:&[u32],known:&mut Known,change:Change) -> bool {
    if !dependencies.contains(&table.oid) || known.is_empty() && matches!(change,Change::Drop(_)) { return false; }
    known.resize(dependencies.len(),Vec::new());
    for (names,_) in known.iter_mut().zip(dependencies).filter(|(_,&d)|d==table.oid) { follow_names(table,names,change); }
    true
}

pub(super) fn follow_names(table:&Table,names:&mut Vec<String>,change:Change) {
    match change {
        Change::Names if names.is_empty() => names.extend(table.columns.iter().map(|c|c.name.clone())),
        Change::Drop(i) if i<names.len() => { names.remove(i); }
        _ => {}
    }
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
pub(super) fn window_exprs<'a>(w:&'a mut sql::Window, out:&mut Vec<&'a mut sql::Expr>) {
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
            let sql::Compound { left,right,rows,.. }=&mut **set;
            pending.push((left,names.clone()));
            pending.push((right,names.clone()));
            for row in rows.iter_mut().flatten() { pending.push((row,names.clone())); }
        }
        let mut expressions=Vec::new();
        let mut items:std::collections::VecDeque<_>=s.from.iter_mut().collect();
        while let Some(f)=items.pop_front() {
            let mut inputs=vec![&mut f.first];
            for j in &mut f.joins {
                inputs.push(&mut j.table);
                if let sql::JoinCondition::On(e)=&mut j.condition { expressions.push(e); }
            }
            for r in inputs {
                if r.nested.is_some() {
                    items.extend(r.nested.iter_mut().map(|inner|&mut **inner));
                } else if r.derived.is_some() {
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
        let mut s = match sql::parse_stored(&self.source)?.pop() {
            Some(Statement::Select(s)) => s,
            _ => return Err(invalid()),
        };
        let mut ids = self.dependencies.iter();
        let mut known = self.known.iter();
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
            if let Some(names) = known.next() { r.known = names.clone(); }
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

    /// Whether it may use the column of a dependency.
    pub(super) fn uses(&self, table: &Table, column: &str) -> bool {
        let i = table.column_index(column);
        self.dependencies.iter().enumerate().filter(|(_,&d)| d == table.oid).any(|(n,_)| {
            let names = self.known.get(n).filter(|names| !names.is_empty());
            match (names,i) {
                (Some(names),Some(i)) => names.get(i).map_or(false,|name| self.mentions(name)),
                _ => self.mentions(column),
            }
        })
    }

    pub(super) fn mentions(&self, column: &str) -> bool {
        words(&self.source).map_or(true,|found| found.contains(column))
    }
}

/// The words of a query, which include every column that it uses. None if it
/// may use all of its relations' columns: it has a `*` or a natural join.
pub(super) fn words(source: &str) -> Option<BTreeSet<String>> {
    use sql::lexer::TokenKind::{Word,Dot,RParen,Op};
    let tokens = sql::lexer::tokenize(source).ok()?;
    let mut found = BTreeSet::new();
    let mut last: Option<&sql::lexer::TokenKind> = None;
    for t in &tokens {
        let all = match &t.kind {
            Word { text,quoted } => {
                found.insert(text.clone());
                !quoted && text == "natural"
            }
            // Not one that multiplies, nor that of count(*).
            Op(op) if op == "*" => match last {
                Some(Word { text,.. }) => matches!(text.as_str(),"select"|"distinct"|"all"),
                Some(Dot | RParen | sql::lexer::TokenKind::Comma) => true,
                _ => false,
            },
            _ => false,
        };
        if all { return None; }
        last = Some(&t.kind);
    }
    Some(found)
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
        // A column that shows as `oid` or another built-in type keeps it.
        let domain = t.seen().and_then(builtin_domains::of_wire)
            .filter(|&(id,array)| builtin_domains::base(id,array) == ty).map_or(0,|(id,_)| id);
        // 0 stands for the default of a text type, which an array doesn't have.
        let collation = match t.collation {
            _ if !collations::collatable(ty) => 0,
            0 | 100 if domain == 19 => 950,
            100 if ty.element().is_none() => 0,
            found => found,
        };
        out.push(ColumnDef { collation,physical:Default::default(), generated:None, identity:None,small:false,domain,name,ty,dimensions: u16::from(ty.element().is_some()),not_null: false,
            max_length: usize::try_from(t.bound.typmod).ok()
                .and_then(|n| if t.bound.ty.element().unwrap_or(t.bound.ty).is_bits() { Some(n) } else { n.checked_sub(4) }),default: None });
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

    /// Whether a stored definition is being bound again.
    pub(super) fn rebinding(&self) -> bool {
        self.bindings.try_borrow().map_or(false,|slot| slot.as_ref().map_or(false,|b| b.expected.is_some()))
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
    pub(super) fn expand(&self, id:u32, v: &Definition) -> Result<query::Plan,SqlError> { self.expand_locked(id,v,Vec::new()) }

    /// The view's query, which also locks the rows that it reads.
    pub(super) fn expand_locked(&self, id:u32, v: &Definition, locks:Vec<sql::RowLock>) -> Result<query::Plan,SqlError> {
        let depth = self.view_depth.get();
        if depth >= 16 { return Err(SqlError::new("54001","stack depth limit exceeded".to_string())); }
        let mut s = v.query(self)?;
        let pull = s.locks.is_empty() && !locks.is_empty();
        if !cursors::is_values(&s) { s.locks.extend(locks); }
        let who=self.view_principal(id,v)?;
        self.view_depth.set(depth + 1);
        let plan = self.view_plan(&s,Some(who),Some(&v.calls),None);
        self.view_depth.set(depth);
        let mut plan = plan?.0;
        if pull { plan.pull(); }
        Ok(plan)
    }

    pub(super) fn create_view(&mut self, v: &sql::View) -> Result<QueryResult,SqlError> {
        let schema = if v.temporary { self.temp_schema(&v.name)? } else {
            // Errors about a view's name have no position.
            self.creation_schema(&v.name).map_err(|e| SqlError { position: None, ..e })?
        };
        let name = &v.name.name;
        let old = self.tables.get(&namespace::key(schema,name)).cloned();
        let (options,check) = if v.materialized { (parameters::heap(&v.parameters)?,None) } else { parameters::view(&v.parameters)? };
        let check = if v.check.is_empty() { check.unwrap_or_default() } else { v.check.clone() };
        if self.relation_exists(schema,name) {
            let msg = format!("relation \"{}\" already exists",name);
            if v.skip { return Ok(QueryResult::command("CREATE MATERIALIZED VIEW".to_string())
                .with_notice("NOTICE",SqlError::new("42P07",format!("{}, skipping",msg)))); }
            if !v.replace { return Err(SqlError::new("42P07",msg)); }
            if let Some(t)=&old { self.require_owner(t.oid,"view",name)?; }
            if old.as_ref().map(Table::kind) != Some("view") { return Err(SqlError::new("42809",format!("\"{}\" is not a view",name))); }
            if let Some(oid)=old.as_ref().map(|t|t.oid) { self.hold_object(oid,format!("v{}",oid),true,&|key,_|key==oid)?; }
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
        if !check.is_empty() {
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
                    if let Some(d) = self.tables.of(id).and_then(|x| x.view.as_ref()) {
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
                key_name: None,comments: BTreeMap::new(),primary_key: Vec::new(),indexes: Vec::new(), part: Default::default(), settings: Default::default() }
        };
        // A replaced view keeps the defaults of its columns, not its options.
        let defaults: Vec<_> = table.columns.iter().map(|c| c.default.clone()).collect();
        table.columns = cols;
        for (c,default) in table.columns.iter_mut().zip(defaults) { c.default = default; }
        let invoker = parameters::invoker(&options);
        table.settings.options = options;
        self.defining_view.set(true);
        let source=self.settle_view(&v.source,literals,|s|self.view_plan(s,None,None,None).map(|_|()));
        self.defining_view.set(false);
        table.view = Some(Definition { source: source?,known: Vec::new(),dependencies,calls,check,
            materialized: v.materialized,invoker,populated: v.populated });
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
        self.settings.maintaining=false;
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

    pub(super) fn alter_view(&mut self, n: &QualifiedName, a: &sql::Alter, materialized: bool) -> Result<QueryResult,SqlError> {
        let kind = if materialized { "materialized view" } else { "view" };
        if self.ddl_table(n)?.kind() != kind { return Err(SqlError::new("42809",format!("\"{}\" is not a {}",n.name,kind))); }
        let common = matches!(a,sql::Alter::RenameRelation(_) | sql::Alter::Rename(..) | sql::Alter::SetSchema(_) | sql::Alter::Set(_) | sql::Alter::Reset(_));
        let own = if materialized { matches!(a,sql::Alter::Cluster(_) | sql::Alter::Storage(..) | sql::Alter::Compression(..) | sql::Alter::Statistics(..) | sql::Alter::ColumnSet(..) | sql::Alter::ColumnReset(..)) }
            else { matches!(a,sql::Alter::Default(..)) };
        if !common && !own {
            return Err(SqlError::new("42809","operation not supported on views".to_string()));
        }
        self.alter(n,a)?;
        Ok(QueryResult::command(format!("ALTER {}",kind.to_ascii_uppercase())))
    }

    /// Let the definitions that read `t` keep their columns when its change.
    pub(super) fn keep_columns(&mut self, t: &Table, change: Change) -> Result<(),SqlError> {
        let mut views = Vec::new();
        for x in self.tables.values() {
            let Some(v) = x.view.as_ref().filter(|v| v.dependencies.contains(&t.oid)) else { continue; };
            let mut v = v.clone();
            if follow(t,&v.dependencies,&mut v.known,change) { views.push(Table { view: Some(v),..x.clone() }); }
        }
        for x in views {
            x.save(self.batch.get_mut().as_mut().ok_or_else(no_transaction)?)?;
            self.tables.insert(x.key(),x);
        }
        let policies: Vec<_> = self.sec().policies.iter().map(|(&id,p)| (id,p.clone())).collect();
        for (id,mut p) in policies {
            if p.keep_columns(t,change) { self.put_policy(id,p)?; }
        }
        Ok(())
    }

    /// The views that read the relation `id` (or one of its columns),
    /// transitively: each view, its label and the label of what it reads.
    pub(super) fn view_dependents(&self, id: u32, label: String, col: Option<&str>) -> Vec<(u32,String,String)> {
        let mut work = vec![(id,label)];
        let mut seen = BTreeSet::new();
        let mut found = Vec::new();
        let column = col.and_then(|c| self.tables.of(id).map(|t| (t,c)));
        while let Some((from,parent)) = work.pop() {
            let mut children = Vec::new();
            for x in self.tables.values() {
                if let Some(v) = &x.view {
                    if !v.dependencies.contains(&from) || (from == id && column.map_or(false,|(t,c)| !self.view_uses(x.oid,v,t,c))) { continue; }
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
        match col {
            None => self.rule_dependents(&relations,gone,cascade,out)?,
            Some(c) => self.rule_column_dependents(t.oid,c,&format!("column {} of table {}",c,t.name),cascade,out)?,
        }
        for (id,label,parent) in self.policy_dependents(&relations) {
            let Some(p) = self.sec().policies.get(&id) else { continue; };
            if gone.objects.contains(&p.table) { continue; }
            out.add_at(id,label,&parent);
            if cascade { self.remove_policy(id)?; }
        }
        Ok(())
    }

    /// The views that need the primary key `name` of `t`, because they show
    /// columns that only it lets them leave out of GROUP BY.
    pub(super) fn key_dependents(&mut self, t: &Table, name: &str, cascade: bool, result: &mut QueryResult) -> Result<(),SqlError> {
        if !t.indexes.iter().any(|x| x.spec.name == name && x.owner == index::Owner::Primary) { return Ok(()); }
        let readers: Vec<u32> = self.tables.values().filter(|x| x.view.as_ref().map_or(false,|v| v.dependencies.contains(&t.oid)))
            .map(|x| x.oid).collect();
        if readers.is_empty() { return Ok(()); }
        // Plan each of them as if the table had no key.
        let key = t.key();
        let Some(old) = self.tables.get(&key).cloned() else { return Ok(()); };
        let mut bare = old.clone();
        bare.primary_key.clear();
        self.tables.insert(key.clone(),bare);
        let needs: Vec<u32> = readers.into_iter().filter(|&id| self.needs_key(id)).collect();
        self.tables.insert(key,old);
        let root = format!("constraint {} on table {}",name,self.reg_name(2205,t.oid));
        let mut found = Cascade::default();
        for id in needs {
            let Some(view) = self.tables.of(id) else { continue; };
            let label = format!("{} {}",view.kind(),view.name);
            found.add_at(id,label.clone(),&root);
            for (oid,label,parent) in self.view_dependents(id,label,None) {
                found.add_at(oid,label,&parent);
                if cascade { self.drop_view(oid)?; }
            }
            if cascade { self.drop_view(id)?; }
        }
        found.finish(cascade,Some(&root),result)
    }

    /// Whether a view now shows a column that its GROUP BY doesn't cover.
    fn needs_key(&self, id: u32) -> bool {
        let Some(v) = self.tables.of(id).and_then(|x| x.view.as_ref()) else { return false; };
        let plan = || self.view_plan(&v.query(self)?,Some(self.view_principal(id,v)?),Some(&v.calls),None);
        matches!(plan(),Err(e) if e.code == codes::GROUPING_ERROR)
    }

    /// Remove one view's catalog entry and storage, if it's still there.
    pub(super) fn drop_view(&mut self, oid: u32) -> Result<(),SqlError> {
        let Some(key) = self.tables.of(oid).map(Table::key) else { return Ok(()); };
        let table = self.tables.remove(&key).ok_or_else(invalid)?;
        self.remove_acl(table.oid)?;
        self.remove_triggers(table.oid,None)?;
        let tx = self.batch.get_mut().as_mut().ok_or_else(no_transaction)?;
        let index_ids: Vec<u32> = table.indexes.iter().map(|i| i.oid).collect();
        for index in table.indexes { tx.drop_relation(index.oid)?; }
        tx.catalog_delete(table.oid)?;
        tx.drop_relation(table.oid)?;
        self.forget_statistics(table.oid,&index_ids)?;
        self.forget_access_method(table.oid)?;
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

/// Whether a view reads one relation and nothing else in FROM: the first of
/// its dependencies.
fn simple(s: &Select) -> bool {
    let [item] = s.from.as_slice() else { return false; };
    item.joins.is_empty() && item.first.derived.is_none() && item.first.function.is_none() &&
        item.first.rows_from.is_empty() && s.ctes.is_empty() && s.set.is_none()
}

/// Keep the original tuple locator through all projections. CHECK OPTION
/// runs in the input namespace of each view, including hidden columns.
pub(super) struct Route {
    pub base: Box<trigger::Events>,
    pub oid: u32,
    /// The view selects from ONLY the table.
    only: bool,
    pub projection: Projection,
    policies: Vec<policies::Filter>,
    /// The base table's column behind each of the view's, if it is one.
    pub mapping: Vec<Option<usize>>,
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
            let Some(id)=v.dependencies.first() else { break; };
            let s=v.query(self)?;
            if !simple(&s) { break; }
            let input=self.trigger_table(*id)?;
            let who=self.view_principal(table.oid,v)?;
            let plan=self.view_plan(&s,Some(who),Some(&v.calls),Some(input))?.0;
            keys=keys.iter().map(|&i|match plan.targets.get(i).and_then(|t|t.bound.kind.column_slot()) {
                Some(n)=>Ok(n),
                _=>Err(SqlError::new("42P10","there is no unique or exclusion constraint matching the ON CONFLICT specification".to_string())),
            }).collect::<Result<_,_>>()?;
            table=input;
        }
        Ok((table,keys))
    }

    /// The events that a relation takes, as bits of 1 << CmdType, and which
    /// of its columns UPDATE can write, or None for all.
    pub(super) fn updatable_oid(&self, oid: u32, triggers: bool) -> (i32,Option<BTreeSet<usize>>) {
        match self.tables.of(oid) {
            Some(t) if t.view.is_some() => {
                let (events,columns) = self.updatable(t,triggers,16);
                (events,Some(columns))
            }
            Some(_) => (28,None),
            _ if self.virtuals.values().any(|t| t.oid == oid) => (28,None),
            _ => (0,None),
        }
    }

    /// `triggers` counts INSTEAD OF triggers, which take any column.
    pub(super) fn updatable(&self, t: &Table, triggers: bool, depth: usize) -> (i32,BTreeSet<usize>) {
        let all = || (0..t.columns.len()).collect::<BTreeSet<_>>();
        let Some(v) = &t.view else { return (28,all()); };
        let mut events = 0;
        if triggers {
            for (tr,_) in self.objects.triggers.values().filter(|(tr,_)| tr.table_oid == t.oid && tr.instead) {
                for e in &tr.events { events |= match e.as_str() { "UPDATE" => 4,"INSERT" => 8,"DELETE" => 16,_ => 0 }; }
            }
        }
        let instead = events & 20 == 20;
        let mut columns = BTreeSet::new();
        if let Some((plan,base)) = self.updatable_plan(t.oid,v).filter(|_| depth > 0 && events != 28) {
            let (below,open) = self.updatable(base,triggers,depth.saturating_sub(1));
            columns = plan.targets.iter().enumerate()
                .filter(|(_,t)| t.bound.kind.column_slot().map_or(false,|n| open.contains(&n))).map(|(i,_)| i).collect();
            events |= below & if columns.is_empty() { 16 } else { 28 };
        }
        (events,if instead { all() } else { columns })
    }

    fn updatable_plan(&self, id: u32, v: &Definition) -> Option<(query::Plan,&Table)> {
        if v.materialized || !simple(&v.query(self).ok()?) { return None; }
        let plan = self.expand(id,v).ok()?;
        if plan.read_only().map_or(false,|r| r != query::NO_COLUMNS) || plan.system_columns() > 0 { return None; }
        Some((plan,self.trigger_table(*v.dependencies.first()?).ok()?))
    }

    pub(super) fn route(&mut self, mut table: Table, op: &'static str, cols: &[String], mut selected:BTreeSet<usize>) -> Result<Route,SqlError> {
        let mut layers = Vec::new();
        let mut cascade = false;
        let mut mapping: Vec<_> = (0..table.columns.len()).map(Some).collect();
        let mut written: BTreeSet<_> = cols.iter().filter_map(|n|table.column_index(n)).collect();
        // A default of the view goes before the one of its base table.
        if op == "INSERT" { written.extend(table.columns.iter().enumerate().filter(|(_,c)| c.default.is_some()).map(|(i,_)| i)); }
        let mut changed = cols.to_vec();
        let mut who=self.relation_role();
        let mut only=false;
        while let Some(v) = &table.view {
            if v.materialized {
                return Err(SqlError::new("42809",format!("cannot change materialized view \"{}\"",table.name)));
            }
            if layers.len() >= 16 { return Err(invalid()); }
            who=self.view_principal(table.oid,v)?;
            let s=v.query(self)?;
            let source = v.dependencies.first().filter(|_| simple(&s));
            only=s.from.first().map_or(false,|f| f.first.only);
            let plan = match source {
                Some(id) => {
                    let input=self.trigger_table(*id)?;
                    self.view_plan(&s,Some(who),Some(&v.calls),Some(input))?.0
                }
                _ => self.expand(table.oid,v)?,
            };
            let reject = |reason: &str| {
                let (verb,doing) = match op { "INSERT" => ("insert into","inserting into"), "DELETE" => ("delete from","deleting from"), _ => ("update","updating") };
                let mut e = SqlError::new("55000",format!("cannot {} view \"{}\"",verb,table.name)).with_detail(reason.to_string());
                e.hint = Some(format!("To enable {} the view, provide an INSTEAD OF {} trigger or an unconditional ON {} DO INSTEAD rule.",doing,op,op));
                e
            };
            if let Some(reason) = plan.read_only() {
                if op != "DELETE" || reason != query::NO_COLUMNS { return Err(reject(reason)); }
            }
            let base = match source {
                Some(id) => self.trigger_table(*id)?.clone(),
                _ => return Err(reject("Views that do not select from a single table or view are not automatically updatable.")),
            };
            if plan.system_columns() > 0 { return Err(reject("Views that refer to system columns are not updatable in rattleDB.")); }
            let slot = |i: usize| plan.targets.get(i).and_then(|t| t.bound.kind.column_slot());
            for i in &mut mapping { *i = i.and_then(slot); }
            let visible=self.visibility(&table,&changed);
            for c in &mut changed {
                let Some(i) = slot(table.column_index(c).ok_or_else(invalid)?) else {
                    return Err(SqlError::new("0A000",format!("cannot {} column \"{}\" of view \"{}\"",
                        if op == "INSERT" { "insert into" } else { "update" },c,table.name))
                        .with_detail("View columns that are not columns of their base relation are not updatable.".to_string()));
                };
                *c = base.columns.get(i).ok_or_else(invalid)?.name.clone();
            }
            for (i,c) in changed.iter().enumerate() {
                if changed.iter().take(i).any(|x| x == c) {
                    return Err(SqlError::new("42601",format!("multiple assignments to same column \"{}\"",c)));
                }
            }
            let slots = changed.iter().map(|name|base.column_index(name).ok_or_else(invalid)).collect::<Result<Vec<_>,_>>()?;
            self.table_right_as(who,&base,&op.to_ascii_lowercase(),&slots)?;
            let mut below=BTreeSet::new();
            // Reading any column of the view takes the right to read all
            // that the view does.
            if !selected.is_empty() {
                for b in plan.targets.iter().map(|t|&t.bound).chain(plan.filter.iter()) { b.read_columns(base.columns.len(),&mut below); }
            }
            selected=below;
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
        Ok(Route { base,oid: table.oid,only,projection,mapping,defaults,policies,written })
    }

}

impl Projection {
    /// What the view shows for a row of the base table, whether or not its
    /// filters pass.
    pub fn image(&self, db: &Engine, row: &Row) -> Result<Row,SqlError> {
        let exec = Execution::new(db);
        let mut row = row.clone();
        for (_,plan,..) in self.layers.iter().rev() {
            row = plan.targets.iter().map(|t| eval(&exec,&t.bound,&row,&[])).collect::<Result<Row,_>>()?;
        }
        Ok(row)
    }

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
    pub fn rows(&self, db: &Engine) -> Result<Vec<(Option<partitions::Spot>,Row)>,SqlError> {
        let mut rows = Vec::new();
        for part in self.stored(db)? {
            for (tid,row) in part.scan(&db.tx()?,db.cancel.as_deref())? {
                if let Some(r) = self.shown(db,row)? { rows.push((Some((part.table.oid,tid)),r)); }
            }
        }
        Ok(rows)
    }

    /// The tables that store the view's rows: one, or its partitions, or
    /// also those that inherit from it.
    pub fn stored<'a>(&self, db: &'a Engine) -> Result<Vec<inherit::Member<'a>>,SqlError> {
        Ok(db.members(db.trigger_table(self.oid)?,self.only))
    }

    /// The view's row for a stored one, unless the view leaves it out.
    pub fn shown(&self, db: &Engine, row: Row) -> Result<Option<Row>,SqlError> {
        for f in &self.policies { if !f.passes(db,&row)? { return Ok(None); } }
        self.projection.project(db,row,false)
    }

    /// Only omitted columns consume defaults. An omitted projected
    /// column may itself be backed by a serial or identity sequence.
    pub fn candidate(&self, db:&Engine, input:&[Value]) -> Result<Row,SqlError> {
        let mut row=Vec::new();
        for (i,b) in self.defaults.iter().enumerate() {
            let at=self.mapping.iter().enumerate().find(|(j,k)| **k==Some(i) && self.written.contains(j));
            row.push(match at {
                Some((j,_))=>input.get(j).ok_or_else(invalid)?.clone(),
                None=>eval(&Execution::new(db),b,&[],&[])?,
            });
        }
        Ok(row)
    }

    pub fn apply(&mut self, db: &mut Engine, tid: Option<partitions::Spot>, new: Option<&mut Row>) -> Result<bool,SqlError> {
        let old = match tid { Some((oid,id)) => {
                let row = db.tx()?.get(oid,id)?;
                match row { Some(row) => Some(db.seen(self.oid,oid,row)?), None => None }
            }, None => None };
        let mut replacement = None;
        if let Some(values) = new.as_ref() {
            let mut row = match &old {
                Some(r) => r.clone(),
                None => self.candidate(db,values)?,
            };
            if old.is_some() {
                for (j,(i,v)) in self.mapping.iter().zip(values.iter()).enumerate() {
                    let Some(i) = i.filter(|_| self.written.contains(&j)) else { continue; };
                    *row.get_mut(i).ok_or_else(invalid)? = v.clone();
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
            Some(v) => self.view_text(t,v,pretty).or_else(|| self.deparse(t,v,pretty)).unwrap_or_else(|| format!("{};",self.current_source(v).unwrap_or_else(|| v.source.clone()))),
            None => String::new(),
        }
    }

    /// What binding the query of the view `id` notes: its literals, casts and
    /// columns. None if it can't be bound now.
    fn view_facts(&self, id: u32, v: &Definition, query: &Select) -> Option<literals::Literals> {
        let who = self.view_principal(id,v).ok()?;
        let depth = self.view_depth.get();
        if depth >= 16 { return None; }
        self.view_depth.set(depth.saturating_add(1));
        let defining = self.defining_view.replace(true);
        let role = self.view_role.replace(Some(who));
        let plan = self.noting(true,|| self.stored(Some(&v.calls),|| self.plan(query,None,None)));
        self.view_role.set(role);
        self.defining_view.set(defining);
        self.view_depth.set(depth);
        plan.ok().map(|(_,facts)| facts)
    }

    pub(super) fn view_reads(&self, id: u32, v: &Definition) -> Option<literals::Literals> {
        self.view_facts(id,v,&v.query(self).ok()?)
    }

    /// Whether the view `id` reads the column of `t`, one of its relations.
    pub(super) fn view_uses(&self, id: u32, v: &Definition, t: &Table, column: &str) -> bool {
        let Some(facts) = self.view_reads(id,v) else { return v.uses(t,column); };
        // `t` may be on its way to a new definition; the view has the old one.
        let stored = self.tables.of(t.oid).unwrap_or(t);
        stored.column_index(column).map_or(false,|i| facts.reads().contains(&(t.oid,column_number(i))))
    }

    /// The query of `v` as PostgreSQL prints it: with the casts that it adds,
    /// each name as it is now, and in its layout.
    fn view_text(&self, t: &Table, v: &Definition, pretty: bool) -> Option<String> {
        let mut old = match sql::parse_stored(&v.source).ok()?.pop() { Some(Statement::Select(s)) => s, _ => return None };
        let mut query = v.query(self).ok()?;
        let facts = self.view_facts(t.oid,v,&query)?;
        // Loading the definition gave these relations their former names.
        let renamed: BTreeSet<usize> = references(&mut old).into_iter().zip(references(&mut query))
            .filter(|(a,b)| a.alias.is_none() && b.alias.is_some()).map(|(_,b)| b.name.position).collect();
        let tokens = sql::lexer::tokenize(&v.source).ok()?;
        let tree = system::Reader::new(self,&facts,tokens,renamed).read(&query,true)?;
        let names: Vec<String> = t.columns.iter().map(|c| c.name.clone()).collect();
        let mut printer = system::Printer::new(self,pretty);
        printer.query(&tree,Some(&names),true)?;
        printer.out.push(';');
        Some(printer.out)
    }

    /// The source of `v` with the relations' present names. Where their
    /// columns have new names too, a list of the old ones follows the alias.
    fn current_source(&self, v: &Definition) -> Option<String> {
        use system::quote;
        let mut old = match sql::parse_stored(&v.source).ok()?.pop() { Some(Statement::Select(s)) => s, _ => return None };
        let mut new = v.query(self).ok()?;
        let mut edits = BTreeMap::new();
        for (a,b) in references(&mut old).into_iter().zip(references(&mut new)) {
            let plain = a.alias.is_none();
            let moved = a.name.name != b.name.name || a.name.schema.is_some() && a.name.schema != b.name.schema;
            if !moved && b.known.is_empty() { continue; }
            let mut name = match &b.name.schema {
                Some(s) if s != "pg_catalog" => format!("{}.{}",quote(s),quote(&b.name.name)),
                _ => quote(&b.name.name),
            };
            let mut list = String::new();
            if !b.known.is_empty() {
                let names: Vec<_> = b.known.iter().enumerate().map(|(i,n)| quote(b.columns.get(i).map_or(n,|c| &c.name))).collect();
                list = format!("({})",names.join(", "));
            }
            let alias = b.alias.as_ref().unwrap_or(&a.name.name);
            if plain { name = format!("{} AS {}{}",name,quote(alias),list); list = String::new(); }
            edits.insert(a.name.position,(name,list));
        }
        if edits.is_empty() { return None; }
        let mut out = String::new();
        let mut at = 0;
        let tokens = sql::lexer::tokenize(&v.source).ok()?;
        let dot = |i: usize| tokens.get(i).map_or(false,|t| t.kind == sql::lexer::TokenKind::Dot);
        for (i,t) in tokens.iter().enumerate() {
            let Some((name,list)) = edits.remove(&t.start) else { continue; };
            let mut last = i;
            while dot(last.saturating_add(1)) { last = last.saturating_add(2); }
            out.push_str(v.source.get(at..t.start)?);
            out.push_str(&name);
            at = tokens.get(last)?.end;
            if list.is_empty() { continue; }
            // An alias, and perhaps its own list, follow the name.
            let mut next = last.saturating_add(1);
            if matches!(&tokens.get(next)?.kind,sql::lexer::TokenKind::Word { text,quoted: false } if text == "as") { next = next.saturating_add(1); }
            let end = tokens.get(next)?.end;
            out.push_str(v.source.get(at..end)?);
            out.push_str(&list);
            at = end;
            if tokens.get(next.saturating_add(1)).map_or(false,|t| t.kind == sql::lexer::TokenKind::LParen) {
                while tokens.get(next).map_or(false,|t| t.kind != sql::lexer::TokenKind::RParen) { next = next.saturating_add(1); }
                at = tokens.get(next)?.end;
            }
        }
        out.push_str(v.source.get(at..)?);
        Some(out)
    }

    /// PostgreSQL's one-relation form elides table qualifiers. Preserve the
    /// defining SQL when the expression printer cannot represent the query.
    fn deparse(&self, t: &Table, v: &Definition, pretty: bool) -> Option<String> {
        use system::{quote,expression};
        let mut s = v.query(self).ok()?;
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
            if let Some(sample) = &f.first.sample {
                let args = sample.args.iter().map(|e| expression(self,e)).collect::<Option<Vec<_>>>()?.join(", ");
                from.push_str(&format!(" TABLESAMPLE {} ({})",quote(&sample.method.name),args));
                if let Some(seed) = &sample.repeatable {
                    from.push_str(&format!(" REPEATABLE ({})",expression(self,seed)?));
                }
            }
        }
        if let Some(b) = base {
            let known = s.from.first().map(|f| f.first.known.clone()).unwrap_or_default();
            if !known.is_empty() && !present(&mut s,&known,b) { return None; }
        }
        for item in &s.items {
            match item {
                SelectItem::Expr { expr,.. } => {
                    let mut sql = expression(self,expr)?;
                    let name = &t.columns.get(parts.len())?.name;
                    if column_name(expr) != *name { sql.push_str(&format!(" AS {}",quote(name))); }
                    parts.push(sql);
                }
                _ if !v.known.is_empty() => return None,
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

/// Give the columns of the one table that `s` reads their present names.
/// A subquery's columns could be another table's: false.
fn present(s: &mut Select, known: &[String], table: &Table) -> bool {
    let mut pending: Vec<&mut sql::Expr> = Vec::new();
    for item in &mut s.items {
        if let SelectItem::Expr { expr,.. } = item { pending.push(expr); }
    }
    pending.extend(s.filter.iter_mut());
    let mut queries = Vec::new();
    while let Some(e) = pending.pop() {
        if let sql::ExprKind::Column { name,.. } = &mut e.kind {
            if let Some(c) = known.iter().position(|k| k == name).and_then(|i| table.columns.get(i)) { *name = c.name.clone(); }
        }
        children(e,&mut pending,&mut queries);
    }
    queries.is_empty()
}
