//! User types in the expressions that definitions store. A definition is read
//! back without an engine or a search path, so each cast to a user type is
//! stored with the type's pin in place of its name, which also keeps it
//! readable after a rename or a move to another schema.

use super::*;
use plpgsql::TypePin;
use sql::{Expr,ExprKind,TypeName};

/// The pin in a type name of a stored expression, if it holds one.
pub(super) fn pin_of(name: &str) -> Option<TypePin> {
    TypePin::read(name.trim_end_matches("[]"))
}

/// The types that the casts of a stored expression name by pin.
pub(super) fn cast_types(e: &Expr) -> Vec<u32> {
    let mut found = Vec::new();
    let mut copy = e.clone();
    let mut pending = vec![&mut copy];
    while let Some(e) = pending.pop() {
        if let ExprKind::Cast { type_name,.. } = &e.kind {
            if let Some(pin) = pin_of(&type_name.name) { found.push(pin.oid); }
        }
        views::children(e,&mut pending,&mut Vec::new());
    }
    found
}

/// Whether an expression reads or writes a user type as text, which
/// PostgreSQL holds to be stable, not immutable: labels can be renamed.
pub(super) fn text_conversion(b: &Bound) -> bool {
    let named = |t: Type| matches!(t.element().unwrap_or(t),Type::Named(id) if id != 2249);
    let string = |t: Type| matches!(t.element().unwrap_or(t),Type::Text | Type::Varchar | Type::Bpchar);
    let mut pending = vec![b];
    while let Some(b) = pending.pop() {
        match &b.kind {
            Kind::Cast { operand,.. } if named(operand.ty) && string(b.ty) => return true,
            Kind::Call(name,args) if name == "#named" && args.iter().any(|a| string(a.ty)) => return true,
            _ => {}
        }
        pending.extend(b.children());
    }
    false
}

fn statistics_text(db: &Engine,e: &Expr) -> Option<String> {
    let text = system::deparse::expression(db,e)?;
    Some(if !matches!(e.kind,ExprKind::Function { .. }) && !text.starts_with('(') { format!("({})",text) } else { text })
}

impl Engine {
    /// An expression of extended statistics, which is stored as source text:
    /// in parentheses unless it's a call, with its pins quoted.
    pub(super) fn statistics_source(&self,e: &Expr) -> Option<String> {
        let mut e = e.clone();
        let mut pending = vec![&mut e];
        while let Some(e) = pending.pop() {
            if let ExprKind::Cast { type_name,.. } = &mut e.kind {
                if let Some(pin) = pin_of(&type_name.name) {
                    let suffix = if type_name.name.ends_with("[]") { "[]" } else { "" };
                    type_name.name = format!("{}{}",pin.write(),suffix);
                }
            }
            views::children(e,&mut pending,&mut Vec::new());
        }
        statistics_text(self,&e)
    }

    /// Such a source as it's shown, with the types' names.
    pub(super) fn statistics_shown(&self,source: &str) -> String {
        if !source.contains(sql::lexer::TYPE_PIN) { return source.to_string(); }
        policies::stored_expression(source).ok().and_then(|e| statistics_text(self,&e))
            .unwrap_or_else(|| source.to_string())
    }

    /// The source of a new rule with the types that it casts to pinned.
    /// `def` is its parse.
    pub(super) fn pinned_rule_source(&self,def: &mut sql::RuleDef,src: &str) -> Result<String,SqlError> {
        let mut edits = BTreeMap::new();
        rules::expressions(def,&mut |e| {
            let ExprKind::Cast { type_name,.. } = &e.kind else { return; };
            if let Some(pin) = self.named_pin(type_name) {
                let suffix = if type_name.dimensions > 0 || type_name.name.ends_with("[]") { "[]" } else { "" };
                edits.insert(type_name.position,format!("{}{}",pin.write(),suffix));
            }
        })?;
        Self::pinned_sql(src,edits)
    }

    /// Stored source text as it's shown, with the types' names for their pins.
    pub(super) fn source_shown(&self,source: &str) -> String {
        let Ok(tokens) = sql::lexer::tokenize(source) else { return source.to_string(); };
        let mut out = String::new();
        let mut at = 0;
        for token in tokens {
            let sql::lexer::TokenKind::Word { text,quoted: true } = &token.kind else { continue; };
            let Some(pin) = TypePin::read(text) else { continue; };
            out.push_str(source.get(at..token.start).unwrap_or(""));
            out.push_str(&self.reg_name(2206,pin.oid));
            at = token.end;
        }
        out.push_str(source.get(at..).unwrap_or(""));
        out
    }

    /// The pin for the name of a user type, as a new definition writes it.
    /// None for a built-in type, and for a name that means nothing, which
    /// binding reports.
    fn named_pin(&self,t: &TypeName) -> Option<TypePin> {
        if pin_of(&t.name).is_some() || self.plain_type(t).is_some() || builtin_domains::lookup(&t.name).is_some()
            || builtin::cast_alias(&t.name).is_some() { return None; }
        if self.named(&t.name).is_none() {
            if let Some(oid) = self.relation_type(&t.name) { return Some(TypePin { oid,base: None }); }
        }
        let (ty,_,domain) = self.resolve_column(t).ok()?;
        self.type_pin(ty,domain)
    }

    /// Pin the casts of an expression that is about to be stored. Returns the
    /// edits that do the same to its source text, by where each name starts.
    pub(super) fn pin_casts(&self,e: &mut Expr) -> BTreeMap<usize,String> {
        let mut edits = BTreeMap::new();
        let mut pending = vec![e];
        while let Some(e) = pending.pop() {
            if let ExprKind::Cast { type_name,.. } = &mut e.kind {
                if let Some(pin) = self.named_pin(type_name) {
                    let suffix = if type_name.dimensions > 0 || type_name.name.ends_with("[]") { "[]" } else { "" };
                    let quoted = pin.write();
                    type_name.name = format!("{}{}",quoted.trim_matches('"'),suffix);
                    edits.insert(type_name.position,format!("{}{}",quoted,suffix));
                }
            }
            views::children(e,&mut pending,&mut Vec::new());
        }
        edits
    }
}
