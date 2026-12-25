//! Date and time literals in stored definitions. PostgreSQL turns a literal
//! into a value when the definition is written. Definitions are stored as SQL
//! here, so a literal that another session could read differently, by its
//! DateStyle, IntervalStyle, TimeZone or clock, is replaced by exact text.
//! Calls of user functions in expressions of tables and domains are replaced
//! by pins in the same way.
use super::*;

/// What binding a definition with a session notes, by position.
#[derive(Default)]
pub(super) struct Literals {
    /// A literal's text and the text that replaces it.
    text: BTreeMap<usize,(String,String)>,
    /// The pin of each user function and operator that's called.
    calls: BTreeMap<usize,String>,
    /// The user operators that it uses, and the functions that it calls by name.
    operators: BTreeSet<u32>,
    direct: BTreeSet<u32>,
    /// The columns that each `*` or `t.*` stands for.
    stars: BTreeMap<usize,String>,
    /// The columns of the functions in FROM, with their types' OIDs.
    functions: BTreeMap<usize,Vec<(String,u32,i32)>>,
    /// The types that casts to user types name.
    types: BTreeMap<usize,(Type,Option<usize>,u32)>,
    /// The relations' columns that it reads, by OID and number.
    reads: BTreeSet<(u32,i16)>,
    /// The OIDs of the types that its casts and literals have.
    has: BTreeSet<u32>,
}

impl Literals {
    pub fn operators(&self) -> &BTreeSet<u32> { &self.operators }
    pub fn direct(&self) -> &BTreeSet<u32> { &self.direct }
    pub fn call(&self,pos:usize) -> Option<&str> { self.calls.get(&pos).map(String::as_str) }
    pub fn cast(&self,pos:usize) -> Option<(Type,Option<usize>,u32)> { self.types.get(&pos).copied() }
    pub fn reads(&self) -> &BTreeSet<(u32,i16)> { &self.reads }
    pub fn has(&self) -> &BTreeSet<u32> { &self.has }
    pub fn function(&self,pos:usize) -> Option<&[(String,u32,i32)]> { self.functions.get(&pos).map(Vec::as_slice) }
}

/// How an expression of a table or domain is bound. Loading a definition and
/// writing rows bind it without a session; only its own text counts then.
/// The session comes in when the definition is written.
pub(super) type Session<'a> = Option<&'a Engine>;

use sql::lexer::PIN;

/// A user function in a stored expression, spelled as the call's name:
/// `#user:OID:RESULT:ARGUMENT,…:PACK`. The types are those that overload
/// resolution chose, so binding needs no catalog, and neither a new
/// search_path nor a new overload can put another function in its place.
/// Arguments from the position PACK on become the VARIADIC array.
///
/// A user operator is stored as the pin of its function, which may be a
/// built-in one, with the operator's OID after the order, which is then empty.
pub(super) struct Pin {
    pub oid: u32,
    pub result: Type,
    pub arguments: Vec<Type>,
    pub pack: Option<usize>,
    /// For named notation: which written argument each parameter takes, and
    /// none for one that's left to its default. Empty for positional calls.
    pub order: Vec<Option<usize>>,
    /// The user operator that was written, or 0.
    pub operator: u32,
}

impl Pin {
    pub fn read(name:&str) -> Option<Pin> {
        let mut parts=name.strip_prefix(PIN)?.split(':');
        // An array is `_` and its element, as arrays of user types have no OID.
        let read=|s:&str| match s.strip_prefix('_') {
            Some(n) => n.parse().ok().and_then(Type::scalar).map(Type::array),
            None => s.parse().ok().and_then(Type::scalar),
        };
        let oid=parts.next()?.parse().ok()?;
        let result=read(parts.next()?)?;
        let list=parts.next()?;
        let arguments=if list.is_empty() { Vec::new() } else { list.split(',').map(read).collect::<Option<_>>()? };
        let pack=parts.next()?;
        let order=match parts.next() {
            Some(list) if !list.is_empty() => list.split(',').map(|s| if s=="_" { Some(None) } else { s.parse().ok().map(Some) }).collect::<Option<_>>()?,
            _ => Vec::new(),
        };
        let operator=match parts.next() { Some(s) => s.parse().ok()?, None => 0 };
        Some(Pin { oid,result,arguments,pack:if pack.is_empty() { None } else { Some(pack.parse().ok()?) },order,operator })
    }

    pub fn write(&self) -> String {
        let ty=|t:&Type| match t { Type::Array(n) => format!("_{}",n),t => t.oid().to_string() };
        let mut out=format!("{}{}:{}:{}:{}",PIN,self.oid,ty(&self.result),
            self.arguments.iter().map(ty).collect::<Vec<_>>().join(","),
            self.pack.map(|n|n.to_string()).unwrap_or_default());
        if !self.order.is_empty() {
            let order:Vec<String>=self.order.iter().map(|n|n.map_or_else(||"_".to_string(),|n|n.to_string())).collect();
            out.push(':');
            out.push_str(&order.join(","));
        }
        if self.operator!=0 { out.push_str(&format!("{}{}",if self.order.is_empty() { "::" } else { ":" },self.operator)); }
        out
    }
}

/// The user functions that a stored expression calls.
pub(super) fn calls(e:&sql::Expr) -> Vec<u32> {
    uses(e).into_iter().map(|u|u.0).filter(|&id|id>=16384).collect()
}

/// The function of each pin in a stored expression, and the user operator
/// that was written for it, or 0.
pub(super) fn uses(e:&sql::Expr) -> Vec<(u32,u32)> {
    let mut e=e.clone();
    let mut found=Vec::new();
    let mut pending=vec![&mut e];
    while let Some(e)=pending.pop() {
        if let ExprKind::Function { name,.. }=&e.kind { found.extend(Pin::read(name).map(|p|(p.oid,p.operator))); }
        views::children(e,&mut pending,&mut Vec::new());
    }
    found
}

impl Engine {
    /// The text that means the same as `src` in any session, if `src` doesn't.
    fn exact(&self,ty:Type,src:&str,pos:usize) -> Result<Option<String>,SqlError> {
        if types::settled(ty,src).map_err(|e|e.or_at(pos))?.is_some() { return Ok(None); }
        Ok(types::format_text(&types::parse_in(ty,src,self.clock()?).map_err(|e|e.or_at(pos))?))
    }

    /// Note a literal of the view that's being defined.
    pub(super) fn note_literal(&self,ty:Type,src:&str,pos:usize) -> Result<(),SqlError> {
        match self.literals.try_borrow_mut().map_err(|_|no_transaction())?.as_mut() {
            Some(found) => { found.has.insert(ty.oid()); }
            None => return Ok(()),
        }
        if let Some(text)=self.exact(ty,src,pos)? {
            if let Some(found)=self.literals.try_borrow_mut().map_err(|_|no_transaction())?.as_mut() {
                found.text.insert(pos,(src.to_string(),text));
            }
        }
        Ok(())
    }

    /// Note a call of a user function in the definition that's being written.
    pub(super) fn note_call(&self,pos:usize,pin:&Pin) {
        if let Ok(mut slot)=self.literals.try_borrow_mut() {
            if let Some(found)=slot.as_mut() {
                found.calls.insert(pos,pin.write());
                if pin.operator==0 { found.direct.insert(pin.oid); } else { found.operators.insert(pin.operator); }
            }
        }
    }

    /// Note the type that a cast names. The search_path may find another one
    /// later, and the stored definition's own order of names is gone by then.
    fn note_type(&self,pos:usize,found:(Type,Option<usize>,u32)) {
        if let Ok(mut slot)=self.literals.try_borrow_mut() {
            if let Some(noted)=slot.as_mut() {
                noted.types.insert(pos,found);
                noted.has.insert(system::declared(self,found.0,found.2));
            }
        }
    }

    /// Note the user type that a literal has.
    pub(super) fn note_literal_type(&self,ty:Type) {
        if let Ok(mut slot)=self.literals.try_borrow_mut() {
            if let Some(found)=slot.as_mut() { found.has.insert(ty.oid()); }
        }
    }

    /// Note that the definition reads a relation's column.
    pub(super) fn note_read(&self,column:(u32,i16)) {
        if let Ok(mut slot)=self.literals.try_borrow_mut() {
            if let Some(found)=slot.as_mut() { found.reads.insert(column); }
        }
    }

    /// `expression_type` for a cast in a query, which is noted.
    pub(super) fn cast_type(&self,t:&sql::TypeName) -> Result<(Type,Option<usize>,u32),SqlError> {
        let found=self.expression_type(t)?;
        self.note_type(t.position,found);
        Ok(found)
    }

    /// Note the columns of a function in FROM.
    pub(super) fn note_function(&self,pos:usize,columns:&[join::Slot]) {
        if let Ok(mut slot)=self.literals.try_borrow_mut() {
            if let Some(found)=slot.as_mut() {
                found.functions.insert(pos,columns.iter().map(|c|(c.name.clone(),c.wire.unwrap_or_else(||system::type_oid(c.ty)),c.typmod)).collect());
            }
        }
    }

    /// Note what a star in the definition that's being written stands for, so
    /// that columns added later don't join in. One whose columns can't all be
    /// named, such as two of one name, stays.
    pub(super) fn note_star(&self,pos:usize,scope:&Scope,slots:&[usize]) {
        let Ok(mut slot)=self.literals.try_borrow_mut() else { return; };
        let Some(found)=slot.as_mut() else { return; };
        let mut list=Vec::new();
        for &i in slots {
            let Some(c)=scope.columns.get(i) else { return; };
            if c.name==join::UNSEEN { continue; }
            let is=|table:Option<&str>| matches!(scope.find(table,&c.name,pos),Ok(Some(n)) if n==i);
            if !c.table.is_empty() && is(Some(&c.table)) { list.push(format!("{}.{}",system::quote(&c.table),system::quote(&c.name))); }
            else if is(None) { list.push(system::quote(&c.name)); }
            else { return; }
        }
        if !list.is_empty() { found.stars.insert(pos,list.join(", ")); }
    }

    /// Run `bind` and return the literals that it noted. Definitions inside
    /// others have texts of their own, so they pass `false`.
    pub(super) fn noting<T>(&self,on:bool,bind:impl FnOnce() -> Result<T,SqlError>) -> Result<(T,Literals),SqlError> {
        let saved=std::mem::replace(&mut *self.literals.try_borrow_mut().map_err(|_|no_transaction())?,
            if on { Some(Literals::default()) } else { None });
        let result=bind();
        let found=std::mem::replace(&mut *self.literals.try_borrow_mut().map_err(|_|no_transaction())?,saved);
        Ok((result?,found.unwrap_or_default()))
    }

    /// The name of the function that a stored call names, without its schema.
    pub(super) fn called_name(&self,name:&str) -> String {
        // A column named after the type that a literal is cast to.
        if let Some(t)=stored_types::pin_of(name).and_then(|p|self.objects.types.get(&p.oid)) { return t.name.clone(); }
        match Pin::read(name).and_then(|p|self.objects.functions.get(&p.oid)) {
            Some(f) => f.name.clone(),
            None => name.rsplit('\0').next().unwrap_or(name).to_string(),
        }
    }

    /// The pin that a name spells, if it's that of an operator with a built-in
    /// function. A client may have written it, so the operator has to match.
    pub(super) fn fitting_operator(&self,name:&str) -> Option<Pin> {
        let pin=Pin::read(name).filter(|p|p.oid<16384)?;
        let o=self.objects.operators.get(&pin.operator)?;
        let declared:Vec<_>=o.def.left.iter().chain(o.def.right.iter()).collect();
        let same=declared.len()==pin.arguments.len()
            && declared.iter().zip(&pin.arguments).all(|(a,ty)|a.declared.poly!=0 || a.ty==*ty);
        if same && o.function==pin.oid && o.result==pin.result { Some(pin) } else { None }
    }

    /// The pin that a name spells, if it still names its function.
    pub(super) fn fitting(&self,name:&str) -> Option<Pin> {
        Pin::read(name).filter(|p|self.objects.functions.get(&p.oid).map_or(false,|f|functions_user::fits(self,f,p)))
    }

    /// Whether an expression may call a user function. Pins of an expression
    /// that's stored already must still fit, since nothing else checks them.
    fn calls_user(&self,e:&sql::Expr) -> Result<bool,SqlError> {
        let mut e=e.clone();
        let mut found=false;
        let mut pending=vec![&mut e];
        while let Some(e)=pending.pop() {
            let symbol=match &e.kind {
                ExprKind::Binary { op,.. }=>Some(op.symbol()),
                ExprKind::Unary { op:sql::UnaryOp::Other(s),.. }=>Some(s.as_str()),
                ExprKind::Unary { op:sql::UnaryOp::Minus,.. }=>Some("-"),
                _=>None,
            };
            if let Some(symbol)=symbol {
                let local=symbol.rsplit_once('.').map_or(symbol,|(_,n)|n);
                found |= self.objects.operators.values().any(|o|o.name==local);
            }
            if let ExprKind::Function { name,.. }=&e.kind {
                if name.starts_with(PIN) {
                    if self.fitting(name).is_none() { return Err(bind::not_exist_function(name,&[],e.position)); }
                } else { found |= name.contains('\0') || self.objects.functions.values().any(|f|f.name==*name); }
            }
            views::children(e,&mut pending,&mut Vec::new());
        }
        Ok(found)
    }

    /// Replace the literals of a stored expression and the names of the user
    /// functions in it, and return the edits for its source. An expression
    /// that doesn't bind is left for the caller to report, unless it calls
    /// a user function: the caller wouldn't find that.
    pub(super) fn settle_expr(&self,e:&mut sql::Expr,bind:impl Fn(&sql::Expr,Session) -> Result<Bound,SqlError>)
        -> Result<BTreeMap<usize,String>,SqlError> {
        let mut edits=self.pin_casts(e);
        if self.calls_user(e)? {
            let outer=self.defining_view.replace(true);
            let bound=self.noting(true,||bind(e,Some(self)));
            self.defining_view.set(outer);
            let calls=bound?.1.calls;
            if calls.values().any(|c|Pin::read(c).map_or(false,|p|p.order.contains(&None))) {
                return Err(SqlError::new("0A000",
                    "a stored expression can't skip a parameter by naming a later one".to_string()));
            }
            let mut pending=vec![&mut *e];
            while let Some(e)=pending.pop() {
                if let Some(pin)=calls.get(&e.position) {
                    // A user operator is stored as the call that it stands
                    // for, which no search path reads differently. No source
                    // is edited: text has no way to write such a call.
                    let operands=match &e.kind {
                        ExprKind::Binary { left,right,.. }=>Some(vec![(**left).clone(),(**right).clone()]),
                        ExprKind::Unary { operand,.. }=>Some(vec![(**operand).clone()]),
                        _=>None,
                    };
                    if let ExprKind::Function { name,.. }=&mut e.kind {
                        *name=pin.clone();
                        edits.insert(e.position,pin.clone());
                    } else if let Some(args)=operands {
                        e.kind=ExprKind::Function { name:pin.clone(),args,star:false,distinct:false,builtin:false };
                    }
                }
                views::children(e,&mut pending,&mut Vec::new());
            }
        }
        let mut texts=BTreeMap::new();
        let Ok(bound)=bind(e,None) else { return Ok(edits); };
        let mut nodes=vec![&bound];
        while let Some(b)=nodes.pop() {
            if let Kind::Cast { operand,.. }=&b.kind {
                if let (Kind::Const(Value::Text(s)),Type::Unknown)=(&operand.kind,operand.ty) {
                    if let Some(text)=self.exact(b.ty,s,operand.pos)? { texts.insert(operand.pos,text); }
                }
            }
            nodes.extend(b.children());
        }
        if texts.is_empty() { return Ok(edits); }
        let mut pending=vec![e];
        while let Some(e)=pending.pop() {
            if let ExprKind::String(raw)=&mut e.kind {
                if let Some(text)=texts.get(&e.position) { *raw=text.clone(); }
            }
            views::children(e,&mut pending,&mut Vec::new());
        }
        edits.extend(texts);
        Ok(edits)
    }

    /// An index's expression or predicate, as it's stored and bound.
    pub(super) fn settled(&self,t:&Table,e:&sql::Expr,clause:&'static str) -> Result<(sql::Expr,Bound),SqlError> {
        let mut e=e.clone();
        self.settle_expr(&mut e,|e,db|t.stored(e,clause,None,db))?;
        // Without the database a user type is named `record` in an error.
        let bound=t.stored(&e,clause,None,None).or_else(|error| match t.stored(&e,clause,None,Some(self)) {
            Err(named) => Err(named),
            Ok(_) => Err(error),
        })?;
        // Not in `stored`, which also reads definitions that older versions
        // accepted.
        if matches!(clause,"index expression"|"index predicate"|"partition key expression")
            && stored_types::text_conversion(&bound) { return Err(stored::volatility_error(clause)); }
        Ok((e,bound))
    }

    pub(super) fn settle_generated(&self,t:&mut Table) -> Result<(),SqlError> {
        let mut done=Vec::new();
        for (i,c) in t.columns.iter().enumerate() {
            let Some(written)=c.generated.as_ref() else { continue; };
            let mut e=written.clone();
            // A rewritten operator changes the tree without an edit of the source.
            self.settle_expr(&mut e,|e,db|t.stored(e,"column generation expression",Some(c),db))?;
            if e!=*written { done.push((i,e)); }
        }
        for (i,e) in done {
            if let Some(c)=t.columns.get_mut(i) { c.generated=Some(e); }
        }
        Ok(())
    }

    /// A view's source with its literals and stars replaced. `noted` came from binding
    /// the whole statement, whose positions aren't those of the source.
    pub(super) fn settle_view(&self,src:&str,noted:Literals,bind:impl FnOnce(&sql::Select) -> Result<(),SqlError>)
        -> Result<String,SqlError> {
        if noted.text.is_empty() && noted.stars.is_empty() { return Ok(src.to_string()); }
        let Some(Statement::Select(s))=sql::parse_stored(src)?.pop() else { return Err(no_transaction()); };
        let ((),found)=self.noting(true,||bind(&s))?;
        let mut out=String::new();
        let mut at=0;
        let mut star=false;
        for token in sql::lexer::tokenize(src)? {
            let mut edit=None;
            if let Some(list)=found.stars.get(&token.start) {
                edit=Some(list.clone());
                star=true;
            }
            if let (Some((old,new)),sql::lexer::TokenKind::String(s))=(found.text.get(&token.start),&token.kind) {
                if old==s { edit=Some(format!("'{}'",new)); }
            }
            if let Some(text)=edit {
                out.push_str(src.get(at..token.start).ok_or_else(no_transaction)?);
                out.push_str(&text);
                at=token.end;
            } else if star { at=token.end; }
            if src.get(token.start..token.end)==Some("*") { star=false; }
        }
        out.push_str(src.get(at..).ok_or_else(no_transaction)?);
        Ok(out)
    }
}
