//! Date and time literals in stored definitions. PostgreSQL turns a literal
//! into a value when the definition is written. Definitions are stored as SQL
//! here, so a literal that another session could read differently, by its
//! DateStyle, IntervalStyle, TimeZone or clock, is replaced by exact text.
use super::*;

/// By position: a literal's text and the text that replaces it.
pub(super) type Literals = BTreeMap<usize,(String,String)>;

impl Engine {
    /// The text that means the same as `src` in any session, if `src` doesn't.
    fn exact(&self,ty:Type,src:&str,pos:usize) -> Result<Option<String>,SqlError> {
        if types::settled(ty,src).map_err(|e|e.or_at(pos))?.is_some() { return Ok(None); }
        Ok(types::format_text(&types::parse_in(ty,src,self.clock()?).map_err(|e|e.or_at(pos))?))
    }

    /// Note a literal of the view that's being defined.
    pub(super) fn note_literal(&self,ty:Type,src:&str,pos:usize) -> Result<(),SqlError> {
        if self.literals.try_borrow().map_err(|_|no_transaction())?.is_none() { return Ok(()); }
        if let Some(text)=self.exact(ty,src,pos)? {
            if let Some(found)=self.literals.try_borrow_mut().map_err(|_|no_transaction())?.as_mut() {
                found.insert(pos,(src.to_string(),text));
            }
        }
        Ok(())
    }

    /// Run `bind` and return the literals that it noted. Definitions inside
    /// others have texts of their own, so they pass `false`.
    pub(super) fn noting<T>(&self,on:bool,bind:impl FnOnce() -> Result<T,SqlError>) -> Result<(T,Literals),SqlError> {
        let saved=std::mem::replace(&mut *self.literals.try_borrow_mut().map_err(|_|no_transaction())?,
            if on { Some(Literals::new()) } else { None });
        let result=bind();
        let found=std::mem::replace(&mut *self.literals.try_borrow_mut().map_err(|_|no_transaction())?,saved);
        Ok((result?,found.unwrap_or_default()))
    }

    /// Replace the literals of a stored expression, which `bind` binds without
    /// a session, and return the edits for its source. An expression that
    /// doesn't bind is left for the caller to report.
    pub(super) fn settle_expr(&self,e:&mut sql::Expr,bind:impl FnOnce(&sql::Expr) -> Result<Bound,SqlError>)
        -> Result<BTreeMap<usize,String>,SqlError> {
        let mut edits=BTreeMap::new();
        let Ok(bound)=bind(e) else { return Ok(edits); };
        let mut nodes=vec![&bound];
        while let Some(b)=nodes.pop() {
            if let Kind::Cast { operand,.. }=&b.kind {
                if let (Kind::Const(Value::Text(s)),Type::Unknown)=(&operand.kind,operand.ty) {
                    if let Some(text)=self.exact(b.ty,s,operand.pos)? { edits.insert(operand.pos,text); }
                }
            }
            nodes.extend(b.children());
        }
        if edits.is_empty() { return Ok(edits); }
        let mut pending=vec![e];
        while let Some(e)=pending.pop() {
            if let ExprKind::String(raw)=&mut e.kind {
                if let Some(text)=edits.get(&e.position) { *raw=text.clone(); }
            }
            views::children(e,&mut pending,&mut Vec::new());
        }
        Ok(edits)
    }

    /// An index's expression or predicate, as it's stored and bound.
    pub(super) fn settled(&self,t:&Table,e:&sql::Expr,clause:&'static str) -> Result<(sql::Expr,Bound),SqlError> {
        let mut e=e.clone();
        self.settle_expr(&mut e,|e|t.stored(e,clause,None))?;
        let bound=t.stored(&e,clause,None)?;
        Ok((e,bound))
    }

    pub(super) fn settle_generated(&self,t:&mut Table) -> Result<(),SqlError> {
        let mut done=Vec::new();
        for (i,c) in t.columns.iter().enumerate() {
            let Some(mut e)=c.generated.clone() else { continue; };
            if !self.settle_expr(&mut e,|e|t.stored(e,"column generation expression",Some(c)))?.is_empty() { done.push((i,e)); }
        }
        for (i,e) in done {
            if let Some(c)=t.columns.get_mut(i) { c.generated=Some(e); }
        }
        Ok(())
    }

    /// A view's source with its literals replaced. `noted` came from binding
    /// the whole statement, whose positions aren't those of the source.
    pub(super) fn settle_view(&self,src:&str,noted:Literals,bind:impl FnOnce(&sql::Select) -> Result<(),SqlError>)
        -> Result<String,SqlError> {
        if noted.is_empty() { return Ok(src.to_string()); }
        let Some(Statement::Select(s))=sql::parse(src)?.pop() else { return Err(no_transaction()); };
        let ((),found)=self.noting(true,||bind(&s))?;
        let mut edits=BTreeMap::new();
        for token in sql::lexer::tokenize(src)? {
            if let (Some((old,new)),sql::lexer::TokenKind::String(s))=(found.get(&token.start),&token.kind) {
                if old==s { edits.insert(token.start,new.clone()); }
            }
        }
        Self::pinned_sql(src,edits)
    }
}
