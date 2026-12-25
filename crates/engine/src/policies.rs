//! Row-local policies are bound without a user-function namespace: the
//! functions that they call are pinned when they are defined. This prevents
//! a changed search_path from substituting code into a policy. A clause
//! with subqueries pins its relations and calls as a view does.
use super::*;
use plpgsql::Cursor;
use roles::{qualified,names};

/// A stored USING or WITH CHECK expression.
#[derive(Clone,Default)]
pub(super) struct Clause {
    pub src:String,
    /// The table's name when this was written, which qualifies its columns.
    pub alias:String,
    /// The relations and calls of a clause with subqueries, in the form of
    /// [`views::Definition`]. A clause without them has none.
    pub dependencies:Vec<u32>,
    pub calls:Vec<u32>,
    pub known:views::Known,
    /// As `known`, for the policy's own table. A clause without subqueries
    /// has its text changed instead.
    pub own:Vec<String>,
}

const PREFIX:&str="SELECT (";
const CLAUSE:&str="policy expressions";

impl Clause {
    pub fn is_empty(&self) -> bool { self.src.is_empty() }

    pub fn queries(&self) -> bool { !self.calls.is_empty() }

    /// Whether it may use the column, of its own table or one that it reads.
    fn reads(&self,table:&Table,column:&str,own:bool) -> bool {
        let name=table.column_index(column).and_then(|i|self.own.get(i)).map_or(column,|n|n.as_str());
        self.queries() && (self.definition().uses(table,column) || own && self.definition().mentions(name))
    }

    fn definition(&self) -> views::Definition {
        views::Definition { materialized:false,invoker:false,populated:true,source:format!("{}{})",PREFIX,self.src),
            check:String::new(),dependencies:self.dependencies.clone(),calls:self.calls.clone(),known:self.known.clone() }
    }
}

#[derive(Clone)]
pub(super) struct Policy {
    pub table:u32,
    pub name:String,
    pub command:String,
    pub permissive:bool,
    pub roles:Vec<u32>,
    pub using:Clause,
    pub check:Clause,
}

impl Policy {
    pub fn clauses(&self) -> [&Clause;2] { [&self.using,&self.check] }

    pub fn keep_columns(&mut self,t:&Table,change:views::Change) -> bool {
        let mut changed=false;
        for c in [&mut self.using,&mut self.check] {
            if !c.queries() { continue; }
            changed|=views::follow(t,&c.dependencies,&mut c.known,change);
            if self.table==t.oid {
                views::follow_names(t,&mut c.own,change);
                changed=true;
            }
        }
        changed
    }
}

#[derive(Clone)]
pub(super) struct Filter {
    allow:Vec<Bound>,
    /// The restrictive ones, by name.
    require:Vec<(String,Bound)>,
    /// The results of subqueries that depend on no row.
    memo:query::SharedMemo,
    queries:bool,
}

impl Filter {
    /// Whether a policy may call a function, which needs the transaction.
    pub fn can_call(&self) -> bool { self.allow.iter().chain(self.require.iter().map(|(_,b)|b)).any(Bound::can_call) }

    pub fn passes(&self,db:&Engine,row:&Row) -> Result<bool,SqlError> {
        self.refusal(db,row).map(|r|r.is_none())
    }

    /// Why `row` is refused, for a message: the quoted name of the restrictive
    /// policy with a space, or nothing when no permissive one allows it.
    pub fn refusal(&self,db:&Engine,row:&Row) -> Result<Option<String>,SqlError> {
        // The tables in its subqueries may have policies of their own.
        if self.queries { db.nested(||self.judge(db,row)) } else { self.judge(db,row) }
    }

    fn judge(&self,db:&Engine,row:&Row) -> Result<Option<String>,SqlError> {
        let exec=Execution::sharing(db,self.memo.clone());
        let test=|b:&Bound| eval(&exec,b,row,&[]).map(|v|is_true(&v));
        let mut allowed=false;
        for b in &self.allow { if test(b)? { allowed=true; break; } }
        if !allowed { return Ok(Some(String::new())); }
        for (name,b) in &self.require { if !test(b)? { return Ok(Some(format!("\"{}\" ",name))); } }
        Ok(None)
    }
}

/// The table's columns under the name that it had when the clause was written.
fn scope(t:&Table,alias:&str,own:&[String]) -> Result<Scope,SqlError> {
    let name=if alias.is_empty() { &t.name } else { alias };
    let renamed;
    let t=if t.name==name { t } else {
        renamed=Table { name:name.to_string(),..t.clone() };
        &renamed
    };
    let name=QualifiedName { name:name.to_string(),schema:None,position:0 };
    let mut scope=Scope::table(t,&sql::TableRef { sample: None, column_types:Vec::new(), item_columns: Vec::new(), lateral:false,rows_from:Vec::new(),name,alias:None,columns:Vec::new(),derived:None,function:None,system_columns:0,known:own.to_vec(),only:false, nested: None })?;
    // A policy reads its table's columns whether or not the user may.
    for c in &mut scope.columns { c.origin=None; }
    Ok(scope)
}

fn bind(t:&Table,alias:&str,expr:&sql::Expr,db:literals::Session) -> Result<Bound,SqlError> {
    let scope=scope(t,alias,&[])?;
    let mut binder=Binder::new(Some(&scope),CLAUSE);
    binder.engine=db;
    let b=binder.bind(expr)?;
    binder.require_bool(b,"POLICY")
}

fn clause(c:&mut Cursor) -> Result<String,SqlError> {
    c.need("(")?;
    let value=c.expr(&[")"])?;
    c.need(")")?;
    Ok(value)
}

/// The syntax tree of a stored policy expression.
pub(super) fn stored_expression(src:&str) -> Result<sql::Expr,SqlError> {
    let Some(Statement::Select(s))=sql::parse_stored(&format!("{}{})",PREFIX,src))?.pop() else { return Err(no_transaction()); };
    only(s)
}

/// The one expression of a wrapped clause.
fn only(mut s:Select) -> Result<sql::Expr,SqlError> {
    match s.items.pop() { Some(SelectItem::Expr { expr,.. }) => Ok(expr),_ => Err(no_transaction()) }
}

fn has_queries(e:&sql::Expr) -> bool {
    let mut e=e.clone();
    let mut queries=Vec::new();
    let mut stack=vec![&mut e];
    while let Some(e)=stack.pop() { views::children(e,&mut stack,&mut queries); }
    !queries.is_empty()
}

/// The parts of `src` that name the table's column `column`.
pub(super) fn mentions(src:&str,column:&str) -> Result<Vec<(usize,usize)>,SqlError> {
    let mut found=Vec::new();
    if src.is_empty() { return Ok(found); }
    let mut root=stored_expression(src)?;
    let mut starts=BTreeSet::new();
    let (mut stack,mut queries)=(vec![&mut root],Vec::new());
    while let Some(e)=stack.pop() {
        if let ExprKind::Column { name,.. }=&e.kind {
            if name==column { starts.insert(e.position.checked_sub(PREFIX.len()).ok_or_else(no_transaction)?); }
        }
        views::children(e,&mut stack,&mut queries);
    }
    let tokens=sql::lexer::tokenize(src)?;
    for (i,t) in tokens.iter().enumerate() {
        if !starts.contains(&t.start) { continue; }
        // The last part of a qualified name is the column's.
        let mut last=t;
        let mut rest=tokens.iter().skip(i.saturating_add(1));
        while let (Some(dot),Some(part))=(rest.next(),rest.next()) {
            if dot.kind!=sql::lexer::TokenKind::Dot { break; }
            last=part;
        }
        found.push((last.start,last.end));
    }
    Ok(found)
}

impl Engine {
    /// The policies on `table` that use its column `column`, by OID.
    pub(super) fn column_policies(&self,table:u32,column:&str) -> Result<Vec<(u32,String)>,SqlError> {
        let mut found=Vec::new();
        let Some(t)=self.tables.of(table) else { return Ok(found); };
        for (&id,p) in &self.sec().policies {
            let mut hit=false;
            for c in p.clauses() {
                hit|=if c.queries() { c.reads(t,column,p.table==table) } else { p.table==table && !mentions(&c.src,column)?.is_empty() };
            }
            if hit {
                found.push((id,format!("policy {} on table {}",p.name,self.reg_name(2205,p.table))));
            }
        }
        Ok(found)
    }

    /// The policies that read one of `relations` in a subquery, with what they read.
    pub(super) fn policy_dependents(&self,relations:&[(u32,String)]) -> Vec<(u32,String,String)> {
        let mut found=Vec::new();
        for (&id,p) in &self.sec().policies {
            for (oid,label) in relations {
                if p.table!=*oid && p.clauses().iter().any(|c|c.dependencies.contains(oid)) {
                    found.push((id,format!("policy {} on table {}",p.name,self.reg_name(2205,p.table)),label.clone()));
                }
            }
        }
        found
    }

    pub(super) fn rename_policy_column(&mut self,table:u32,old:&str,new:&str) -> Result<(),SqlError> {
        for (id,_) in self.column_policies(table,old)? {
            let Some(mut p)=self.sec().policies.get(&id).cloned() else { continue; };
            if p.table!=table { continue; }
            for c in [&mut p.using,&mut p.check] {
                if c.queries() { continue; }
                let src=&mut c.src;
                for (start,end) in mentions(src,old)?.into_iter().rev() {
                    let (head,tail)=(src.get(..start),src.get(end..));
                    let (Some(head),Some(tail))=(head,tail) else { return Err(no_transaction()); };
                    *src=format!("{}{}{}",head,system::quote(new),tail);
                }
            }
            self.put_policy(id,p)?;
        }
        Ok(())
    }

    /// Run `f` one level deeper in stored definitions that read tables.
    fn nested<T>(&self,f:impl FnOnce() -> Result<T,SqlError>) -> Result<T,SqlError> {
        let depth=self.view_depth.get();
        if depth>=16 { return Err(SqlError::new("54001","stack depth limit exceeded".to_string())); }
        self.view_depth.set(depth+1);
        let result=f();
        self.view_depth.set(depth);
        result
    }

    /// Bind a clause for reading or writing `t` as `who`.
    fn policy_expression(&self,t:&Table,c:&Clause,who:u32) -> Result<Option<Bound>,SqlError> {
        if c.is_empty() { return Ok(None); }
        if !c.queries() { return bind(t,&c.alias,&stored_expression(&c.src)?,None).map(Some); }
        let e=only(c.definition().query(self)?)?;
        let previous=self.view_role.replace(Some(who));
        let bound=self.nested(||self.noting(false,||self.stored(Some(&c.calls),||self.policy_query(t,&c.alias,&c.own,&e))));
        self.view_role.set(previous);
        bound.map(|((b,_),_)|Some(b))
    }

    /// Bind a clause as its table's owner, to see what its names mean.
    pub(super) fn bind_clause(&self,t:&Table,c:&Clause) -> Result<Bound,SqlError> {
        let e=if c.queries() { only(c.definition().query(self)?)? } else { stored_expression(&c.src)? };
        if !c.queries() { return bind(t,&c.alias,&e,Some(self)); }
        let role=self.view_role.replace(Some(self.owner_id(t.oid)));
        let bound=self.nested(||self.stored(Some(&c.calls),||self.policy_query(t,&c.alias,&c.own,&e)));
        self.view_role.set(role);
        bound.map(|(b,_)|b)
    }

    /// A clause as PostgreSQL prints it.
    pub(super) fn policy_text(&self,t:&Table,c:&Clause,pretty:bool) -> Option<String> {
        let e=if c.queries() { only(c.definition().query(self).ok()?).ok()? } else { stored_expression(&c.src).ok()? };
        let role=self.view_role.replace(Some(self.owner_id(t.oid)));
        let defining=self.defining_view.replace(true);
        let bound=self.nested(||self.noting(true,||self.stored(Some(&c.calls),||self.policy_query(t,&c.alias,&c.own,&e))));
        self.defining_view.set(defining);
        self.view_role.set(role);
        let (_,facts)=bound.ok()?;
        let tokens=sql::lexer::tokenize(&format!("{}{})",PREFIX,c.src)).ok()?;
        system::settled(self,system::Place::Policy(t,&c.alias,&c.own),&e,&facts,tokens,pretty).map(|s|s.0)
    }

    fn policy_query(&self,t:&Table,alias:&str,own:&[String],e:&sql::Expr) -> Result<Bound,SqlError> {
        let scope=scope(t,alias,own)?;
        let mut binder=Binder::query(self,Some(&scope),CLAUSE);
        let b=binder.bind(e)?;
        binder.require_bool(b,"POLICY")
    }

    /// The stored form of a clause with subqueries.
    fn policy_queries(&self,t:&Table,src:&str,mut s:Select) -> Result<Clause,SqlError> {
        let mut dependencies=Vec::new();
        for r in views::references(&mut s.clone()) {
            let x=self.lookup(&r.name)?;
            if x.schema==temporary::TEMP {
                return Err(SqlError::new("0A000","policies cannot reference temporary relations".to_string()));
            }
            dependencies.push(x.oid);
        }
        let e=only(std::mem::take(&mut s))?;
        let outer=self.defining_view.replace(true);
        let bound=self.noting(true,||self.stored(None,||self.policy_query(t,&t.name,&[],&e)));
        let source=bound.and_then(|((_,calls),literals)| {
            let full=format!("{}{})",PREFIX,src);
            let source=self.settle_view(&full,literals,|s|self.stored(None,||self.policy_query(t,&t.name,&[],&only(s.clone())?)).map(|_|()))?;
            Ok((source,calls))
        });
        self.defining_view.set(outer);
        let (source,calls)=source?;
        let src=source.strip_prefix(PREFIX).and_then(|s|s.strip_suffix(')')).ok_or_else(no_transaction)?.to_string();
        Ok(Clause { src,alias:t.name.clone(),dependencies,calls,..Clause::default() })
    }

    fn policy_clause(&self,t:&Table,c:&mut Cursor) -> Result<Clause,SqlError> {
        let src=clause(c)?;
        let Some(Statement::Select(mut s))=sql::parse_stored(&format!("{}{})",PREFIX,src))?.pop() else { return Err(no_transaction()); };
        if let Some(SelectItem::Expr { expr,.. })=s.items.first() {
            if has_queries(expr) { return self.policy_queries(t,&src,s); }
        }
        let Some(SelectItem::Expr { expr,.. })=s.items.first_mut() else { return Err(no_transaction()); };
        let mut edits=BTreeMap::new();
        let mut found=self.pin_literals(expr)?;
        found.extend(self.settle_expr(expr,|e,db|bind(t,"",e,db))?);
        for (pos,text) in found {
            edits.insert(pos.checked_sub(PREFIX.len()).ok_or_else(no_transaction)?,text);
        }
        let clause=Clause { src:Self::pinned_sql(&src,edits)?,alias:t.name.clone(),..Clause::default() };
        self.policy_expression(t,&clause,self.uid())?;
        Ok(clause)
    }

    pub(super) fn policy_command(&mut self,c:&mut Cursor,verb:&str,row:bool) -> Result<QueryResult,SqlError> {
        let skip=verb=="drop" && c.eat("if");
        if skip { c.need("exists")?; }
        let name=if row { c.eat("only"); String::new() } else { let s=c.id()?; c.need("on")?; s };
        let table=self.ddl_table(&qualified(c)?)?;
        self.require_owner(table.oid,"table",&table.name)?;
        if table.view.is_some() || table.schema==temporary::TEMP {
            return Err(SqlError::new("42809","policies require a permanent table".to_string()));
        }
        if row {
            let mut a=self.acl(table.oid,"table");
            if c.eat("enable") { a.enabled=true; }
            else if c.eat("disable") { a.enabled=false; }
            else { a.force=!c.eat("no"); c.need("force")?; }
            c.need("row")?; c.need("level")?; c.need("security")?;
            self.put_acl(a)?;
            return Ok(QueryResult::command("ALTER TABLE".to_string()));
        }
        let found=self.sec().policies.iter().find(|(_,p)| p.name==name && p.table==table.oid);
        let q=QueryResult::command(format!("{} POLICY",verb.to_ascii_uppercase()));
        let mut id=0;
        let mut p=if let Some((&oid,p))=found {
            if verb=="create" { return Err(SqlError::new("42710",format!("policy \"{}\" for table \"{}\" already exists",name,table.name))); }
            if verb=="drop" {
                c.eat("cascade"); c.eat("restrict");
                self.remove_policy(oid)?;
                return Ok(q);
            }
            id=oid;
            p.clone()
        } else {
            if verb!="create" {
                let msg=format!("policy \"{}\" for table \"{}\" does not exist",name,table.name);
                if skip { return Ok(q.with_notice("NOTICE",SqlError::new("00000",format!("{}, skipping",msg)))); }
                return Err(SqlError::new("42704",msg));
            }
            Policy { table:table.oid,name,command:"all".to_string(),permissive:true,roles:vec![0],using:Clause::default(),check:Clause::default() }
        };
        if c.eat("rename") {
            c.need("to")?; p.name=c.id()?;
            if self.sec().policies.values().any(|a|a.table==p.table && a.name==p.name) {
                return Err(SqlError::new("42710","policy already exists".to_string()));
            }
        }
        if c.eat("as") { p.permissive=c.eat("permissive"); if !p.permissive { c.need("restrictive")?; } }
        if c.eat("for") {
            p.command=c.id()?;
            if !matches!(p.command.as_str(),"all"|"select"|"insert"|"update"|"delete") { return Err(c.bad()); }
        }
        if c.eat("to") { p.roles=names(c)?.iter().map(|n|self.grantee(n)).collect::<Result<_,_>>()?; }
        // PostgreSQL gives no position in a policy's expression.
        let plain=|mut e:SqlError| { e.position=None; e };
        if c.eat("using") { p.using=self.policy_clause(table,c).map_err(plain)?; }
        if c.eat("with") { c.need("check")?; p.check=self.policy_clause(table,c).map_err(plain)?; }
        if p.command=="insert" && !p.using.is_empty() { return Err(SqlError::new("42601","only WITH CHECK expression allowed for INSERT".to_string())); }
        if matches!(p.command.as_str(),"select"|"delete") && !p.check.is_empty() {
            return Err(SqlError::new("42601","WITH CHECK cannot be applied to SELECT or DELETE".to_string()));
        }
        if id==0 { id=self.allocate_security()?; }
        self.put_policy(id,p)?;
        Ok(q)
    }

    pub(super) fn protected(&self,t:&Table) -> bool {
        self.protected_as(t,self.uid())
    }

    pub(super) fn protected_as(&self,t:&Table,who:u32) -> bool {
        let Some(a)=self.sec().acls.get(&t.oid) else { return false; };
        a.enabled && !self.sec().admin(who) && !self.sec().roles.get(&who).map_or(false,|r|r.bypass)
            && (a.force || !self.sec().has(who,a.owner,"usage"))
    }

    pub(super) fn row_filter(&self,t:&Table,op:&str,check:bool) -> Result<Option<Filter>,SqlError> {
        self.row_filter_as(t,op,check,self.uid())
    }

    pub(super) fn row_filter_as(&self,t:&Table,op:&str,check:bool,who:u32) -> Result<Option<Filter>,SqlError> {
        if !self.protected_as(t,who) { return Ok(None); }
        if self.settings.value("row_security") == Some("off") {
            return Err(roles::denied(format!("query would be affected by row-level security policy for table \"{}\"",t.name)));
        }
        let mut f=Filter { allow:Vec::new(),require:Vec::new(),memo:query::SharedMemo::default(),queries:false };
        let applicable:Vec<_>=self.applicable(t.oid,op,who).collect();
        if applicable.iter().any(|p|p.clauses().iter().any(|c|c.queries())) {
            self.policy_cycle(t.oid,op,who,&mut Vec::new(),&mut BTreeSet::new())?;
            f.queries=true;
        }
        for p in applicable {
            let src=if check && !p.check.is_empty() { &p.check } else { &p.using };
            // An absent clause contributes no qualification. In particular,
            // it cannot satisfy the permissive disjunction on its own.
            let Some(b)=self.policy_expression(t,src,who)? else { continue; };
            if p.permissive { f.allow.push(b); } else { f.require.push((p.name.clone(),b)); }
        }
        f.require.sort_by(|a,b|a.0.cmp(&b.0));
        Ok(Some(f))
    }

    fn applicable<'a>(&'a self,table:u32,op:&'a str,who:u32) -> impl Iterator<Item=&'a Policy> {
        self.sec().policies.values().filter(move |p| p.table==table && (p.command=="all" || p.command.eq_ignore_ascii_case(op))
            && p.roles.iter().any(|&r|r==0 || self.sec().has(who,r,"usage")))
    }

    /// Refuse policies whose subqueries lead back to a table that's being
    /// filtered, before a row is read, as PostgreSQL's rewriter does.
    fn policy_cycle(&self,table:u32,op:&str,who:u32,active:&mut Vec<u32>,done:&mut BTreeSet<(u32,u32)>) -> Result<(),SqlError> {
        let inputs:BTreeSet<u32>=self.applicable(table,op,who).flat_map(|p|p.clauses())
            .flat_map(|c|c.dependencies.iter().copied()).collect();
        if inputs.is_empty() { return Ok(()); }
        if active.contains(&table) {
            return Err(SqlError::new("42P17",format!("infinite recursion detected in policy for relation \"{}\"",self.reg_name(2205,table))));
        }
        // Binding stops at the same depth.
        if active.len()>=16 { return Ok(()); }
        active.push(table);
        let mut work:Vec<_>=inputs.into_iter().map(|id|(id,who)).collect();
        while let Some((id,who))=work.pop() {
            if !done.insert((id,who)) && !active.contains(&id) { continue; }
            let Some(t)=self.tables.of(id) else { continue; };
            if let Some(v)=t.view.as_ref().filter(|v|!v.materialized) {
                let who=self.view_principal(id,v)?;
                work.extend(v.dependencies.iter().map(|&d|(d,who)));
            } else if self.protected_as(t,who) {
                self.policy_cycle(id,"select",who,active,done)?;
            }
        }
        active.pop();
        Ok(())
    }
}
