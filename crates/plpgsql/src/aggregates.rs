//! `CREATE`, `DROP` and `ALTER AGGREGATE`. The engine gives the options their
//! meaning; this only reads them.
use super::*;
use ddl::Argument;
use parser::Cursor;
use sql::lexer::TokenKind as K;

/// The options that name a function, in the order the engine stores them.
pub const SUPPORT: [&str; 8] = ["sfunc", "finalfunc", "combinefunc", "msfunc", "minvfunc", "mfinalfunc",
    "serialfunc", "deserialfunc"];

#[derive(Default)]
pub struct AggregateDef {
    pub replace: bool,
    /// The schema, if written, before a NUL.
    pub name: String,
    pub args: Vec<Argument>,
    /// `ORDER BY` was written in the argument list.
    pub ordered: bool,
    /// The `(basetype = ...)` form, without an argument list.
    pub old_style: bool,
    /// One function name for each of [`SUPPORT`], if written.
    pub support: [Option<String>; 8],
    pub stype: Option<Argument>,
    pub mstype: Option<Argument>,
    /// `None` inside is `ANY`.
    pub basetype: Option<Option<Argument>>,
    pub initcond: Option<String>,
    pub minitcond: Option<String>,
    pub extra: bool,
    pub mextra: bool,
    pub modify: Option<String>,
    pub mmodify: Option<String>,
    pub parallel: Option<String>,
    pub sortop: Option<String>,
    pub sspace: Option<String>,
    pub msspace: Option<String>,
    pub hypothetical: bool,
    pub unknown: Vec<String>,
}

/// An aggregate's name and argument types.
pub type AggregateRef = (String, Vec<Argument>);

impl Cursor<'_> {
    /// `(*)`, `()` or a list of argument types.
    pub(super) fn aggregate_arguments(&mut self) -> Result<Vec<Argument>> {
        if self.word(0) == "(" && self.word(1) == "*" && self.word(2) == ")" {
            for _ in 0..3 { self.bump(); }
            return Ok(Vec::new());
        }
        self.arguments()
    }

    fn type_value(&mut self) -> Result<Argument> {
        let (ty, declared) = if matches!(self.kind(), K::String(_)) {
            let text = self.string()?;
            Cursor::new(&text)?.ty()?
        } else { self.ty()? };
        let mut declared = declared;
        declared.span = (0, 0);
        Ok(Argument { name: String::new(), ty, declared, mode: "in".to_string(), default: String::new(),
            bindings: Vec::new() })
    }

    fn option_text(&mut self) -> Result<String> {
        match self.kind() {
            K::String(_) => self.string(),
            _ => self.expr(&[",", ")"]),
        }
    }

    fn option_flag(&mut self) -> Result<bool> {
        if !self.eat("=") { return Ok(true); }
        let text = self.option_text()?.to_ascii_lowercase();
        Ok(matches!(text.as_str(), "true" | "on" | "1" | "yes"))
    }

    fn option_name(&mut self) -> Result<String> {
        if self.eat("operator") {
            self.need("(")?;
            let inner = self.expr(&[")"])?;
            self.need(")")?;
            return Ok(inner);
        }
        self.expr(&[",", ")"])
    }

    fn aggregate_option(&mut self, d: &mut AggregateDef) -> Result<()> {
        let name = self.id()?;
        let slot = SUPPORT.iter().position(|n| *n == name || name == "sfunc1" && *n == "sfunc");
        if let Some(slot) = slot {
            self.need("=")?;
            let value = self.object()?;
            if let Some(to) = d.support.get_mut(slot) { *to = Some(value); }
            return Ok(());
        }
        match name.as_str() {
            "finalfunc_extra" => d.extra = self.option_flag()?,
            "mfinalfunc_extra" => d.mextra = self.option_flag()?,
            "hypothetical" => d.hypothetical = self.option_flag()?,
            "stype" | "stype1" => { self.need("=")?; d.stype = Some(self.type_value()?); }
            "mstype" => { self.need("=")?; d.mstype = Some(self.type_value()?); }
            "basetype" => {
                self.need("=")?;
                let any = match self.kind() {
                    K::String(s) => s.eq_ignore_ascii_case("any"),
                    K::Word { text, .. } => text.eq_ignore_ascii_case("any"),
                    _ => false,
                };
                d.basetype = Some(if any { self.bump(); None } else { Some(self.type_value()?) });
            }
            "initcond" | "initcond1" => { self.need("=")?; d.initcond = Some(self.option_text()?); }
            "minitcond" => { self.need("=")?; d.minitcond = Some(self.option_text()?); }
            "finalfunc_modify" => { self.need("=")?; d.modify = Some(self.option_text()?); }
            "mfinalfunc_modify" => { self.need("=")?; d.mmodify = Some(self.option_text()?); }
            "parallel" => { self.need("=")?; d.parallel = Some(self.option_text()?); }
            "sspace" => { self.need("=")?; d.sspace = Some(self.option_text()?); }
            "msspace" => { self.need("=")?; d.msspace = Some(self.option_text()?); }
            "sortop" => { self.need("=")?; d.sortop = Some(self.option_name()?); }
            _ => {
                d.unknown.push(name);
                if self.eat("=") { self.until(&[",", ")"]); }
            }
        }
        Ok(())
    }

    /// The rest of `CREATE [OR REPLACE] AGGREGATE`.
    pub(super) fn create_aggregate(&mut self, replace: bool) -> Result<AggregateDef> {
        let mut d = AggregateDef { replace, name: self.object()?, ..AggregateDef::default() };
        d.old_style = self.word(0) == "(" && self.word(2) == "=";
        if !d.old_style {
            let mut depth = 0usize;
            let mut k = 0usize;
            loop {
                match self.word(k) {
                    "(" => depth = depth.saturating_add(1),
                    ")" => depth = depth.saturating_sub(1),
                    "order" => d.ordered = true,
                    "" => break,
                    _ => {}
                }
                if depth == 0 { break; }
                k = k.saturating_add(1);
            }
            if d.ordered {
                for _ in 0..=k { self.bump(); }
            } else {
                d.args = self.aggregate_arguments()?;
            }
        }
        self.need("(")?;
        loop {
            self.aggregate_option(&mut d)?;
            if !self.eat(",") { break; }
        }
        self.need(")")?;
        Ok(d)
    }

    pub(super) fn aggregate_list(&mut self) -> Result<Vec<AggregateRef>> {
        let mut list = Vec::new();
        loop {
            let name = self.object()?;
            if self.word(0) != "(" { return Err(self.bad()); }
            list.push((name, self.aggregate_arguments()?));
            if !self.eat(",") { break; }
        }
        Ok(list)
    }
}
