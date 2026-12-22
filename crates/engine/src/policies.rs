//! Row-local policies are bound without a user-function namespace. This
//! prevents a changed search_path from substituting code into a policy.
use super::*;
use plpgsql::Cursor;
use roles::{qualified,names};

#[derive(Clone)]
pub(super) struct Policy {
    pub table:u32,
    pub name:String,
    pub command:String,
    pub permissive:bool,
    pub roles:Vec<u32>,
    pub using:String,
    pub check:String,
}

pub(super) struct Filter {
    allow:Vec<Bound>,
    require:Vec<Bound>,
}

impl Filter {
    pub fn passes(&self,db:&Engine,row:&Row) -> Result<bool,SqlError> {
        let exec=Execution::new(db);
        let test=|b:&Bound| eval(&exec,b,row,&[]).map(|v|is_true(&v));
        for b in &self.require { if !test(b)? { return Ok(false); } }
        for b in &self.allow { if test(b)? { return Ok(true); } }
        Ok(false)
    }
}

fn expression(t:&Table,src:&str) -> Result<Option<Bound>,SqlError> {
    if src.is_empty() { return Ok(None); }
    let stmts=sql::parse(&format!("SELECT ({})",src))?;
    let Some(Statement::Select(s))=stmts.first() else { return Err(no_transaction()); };
    let Some(SelectItem::Expr { expr,.. })=s.items.first() else { return Err(no_transaction()); };
    let name=QualifiedName { name:t.name.clone(),schema:None,position:0 };
    let scope=Scope::table(t,&sql::TableRef { column_types:Vec::new(), lateral:false,rows_from:Vec::new(),name,alias:None,columns:Vec::new(),derived:None,function:None,system_columns:0 })?;
    let mut binder=Binder::new(Some(&scope),"POLICY");
    let b=binder.bind(expr)?;
    binder.require_bool(b,"POLICY").map(Some)
}

fn clause(c:&mut Cursor) -> Result<String,SqlError> {
    c.need("(")?;
    let value=c.expr(&[")"])?;
    c.need(")")?;
    Ok(value)
}

/// The syntax tree of a stored policy expression.
pub(super) fn stored_expression(src:&str) -> Result<sql::Expr,SqlError> {
    let Some(Statement::Select(mut s))=sql::parse(&format!("SELECT ({})",src))?.pop() else { return Err(no_transaction()); };
    let Some(SelectItem::Expr { expr,.. })=s.items.pop() else { return Err(no_transaction()); };
    Ok(expr)
}

impl Engine {
    fn policy_clause(&self,t:&Table,c:&mut Cursor) -> Result<String,SqlError> {
        let src=clause(c)?;
        let prefix="SELECT (";
        let Some(Statement::Select(mut s))=sql::parse(&format!("{}{})",prefix,src))?.pop() else { return Err(no_transaction()); };
        let Some(SelectItem::Expr { expr,.. })=s.items.first_mut() else { return Err(no_transaction()); };
        let mut edits=BTreeMap::new();
        let mut found=self.pin_literals(expr)?;
        if let Ok(Some(b))=expression(t,&src) { found.extend(self.settle_expr(expr,|_|Ok(b))?); }
        for (pos,text) in found {
            edits.insert(pos.checked_sub(prefix.len()).ok_or_else(no_transaction)?,text);
        }
        Self::pinned_sql(&src,edits)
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
                self.objects.security.policies.remove(&oid);
                self.forget_security(oid)?;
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
            Policy { table:table.oid,name,command:"all".to_string(),permissive:true,roles:vec![0],using:String::new(),check:String::new() }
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
        if c.eat("using") { p.using=self.policy_clause(table,c)?; }
        if c.eat("with") { c.need("check")?; p.check=self.policy_clause(table,c)?; }
        if p.command=="insert" && !p.using.is_empty() { return Err(SqlError::new("42601","only WITH CHECK expression allowed for INSERT".to_string())); }
        if matches!(p.command.as_str(),"select"|"delete") && !p.check.is_empty() {
            return Err(SqlError::new("42601","WITH CHECK cannot be applied to SELECT or DELETE".to_string()));
        }
        expression(table,&p.using)?;
        expression(table,&p.check)?;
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
        let mut f=Filter { allow:Vec::new(),require:Vec::new() };
        for p in self.sec().policies.values() {
            if p.table!=t.oid || p.command!="all" && !p.command.eq_ignore_ascii_case(op) { continue; }
            if !p.roles.iter().any(|&r|r==0 || self.sec().has(who,r,"usage")) { continue; }
            let src=if check && !p.check.is_empty() { &p.check } else { &p.using };
            // An absent clause contributes no qualification. In particular,
            // it cannot satisfy the permissive disjunction on its own.
            let Some(b)=expression(t,src)? else { continue; };
            if p.permissive { f.allow.push(b); } else { f.require.push(b); }
        }
        Ok(Some(f))
    }
}
