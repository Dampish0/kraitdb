//! A stored query read the way PostgreSQL's parser analysis reads it: each
//! expression with its type, and with the casts that PostgreSQL adds.
//! `query_text` prints the result. Everything here returns `None` for what
//! it can't be sure of; the caller then falls back to the written source.

use super::*;
use super::resolve::{How,RECORD,TEXT,UNKNOWN};
use sql::lexer::{Token,TokenKind};
use sql::{BinaryOp,JoinCondition,JoinKind,TableRef,UnaryOp};

#[derive(Clone, PartialEq)]
pub(crate) struct Node { pub kind: Form, pub ty: u32, pub typmod: i32 }

/// What a sub-query in an expression is for.
#[derive(Clone, PartialEq)]
pub(crate) enum Link { Scalar, Exists, Array, Any(String), All(String) }

/// The calls that PostgreSQL prints in SQL's own syntax.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Shape { CollationFor, Zone, Extract, Trim(&'static str), Position, Substring, Similar, Overlay }

#[derive(Clone, PartialEq)]
pub(crate) enum Form {
    /// A literal by its text; one of type `UNKNOWN` has none yet.
    Const(String),
    Null,
    /// A column; no name stands for the whole row, whose type is `label`.
    Var { table: Option<String>, name: Option<String>, level: usize, label: String },
    /// Stands for a value that is not printed.
    Param,
    Op { symbol: String, args: Vec<Node> },
    Call(Box<Call>),
    Shaped(Shape,Vec<Node>),
    Keyword(String),
    Cast { how: How, explicit: bool, arg: Box<Node> },
    And(Vec<Node>),
    Or(Vec<Node>),
    Not(Box<Node>),
    IsNull(Box<Node>,bool),
    Is(Box<Node>,&'static str),
    Distinct(Vec<Node>),
    /// `left op ANY (array)`, or `ALL`.
    Each { symbol: String, all: bool, args: Vec<Node> },
    Rows { symbol: String, left: Vec<Node>, right: Vec<Node> },
    Query { link: Link, test: Vec<Node>, row: bool, query: Box<Tree> },
    Case { arg: Option<Box<Node>>, whens: Vec<(Node,Node)>, other: Box<Node> },
    List(&'static str,Vec<Node>),
    Array(Vec<Node>),
    Row(Vec<Node>),
    /// Each axis: its lower bound or index, and a slice's upper bound.
    Get { base: Box<Node>, axes: Vec<(Option<Node>,Option<Option<Node>>)> },
    Field(Box<Node>,String),
    /// With the collation's name as SQL writes it.
    Collate(Box<Node>,String),
    /// The words of an SQL/XML form, each run of them before an argument.
    Xml(Vec<(String,Option<Node>)>),
}

#[derive(Clone, PartialEq)]
pub(crate) struct Call {
    pub name: String,
    pub args: Vec<Node>,
    /// The parameter names of named notation, for the last arguments.
    pub names: Vec<Option<String>>,
    pub variadic: bool,
    pub aggregate: bool,
    pub distinct: bool,
    pub star: bool,
    /// Whether `order` belongs in WITHIN GROUP.
    pub within: bool,
    pub order: Vec<Key>,
    pub filter: Option<Node>,
    pub over: Option<Over>,
}

#[derive(Clone, PartialEq)]
pub(crate) enum Over { Name(String), Spec(Spec) }

#[derive(Clone, PartialEq)]
pub(crate) struct Spec {
    pub base: Option<String>,
    pub partition: Vec<Node>,
    pub order: Vec<Key>,
    pub frame: Option<Frame>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Frame { pub unit: String, pub start: Limit, pub end: Limit, pub exclude: String }

#[derive(Clone, PartialEq)]
pub(crate) enum Limit { Before(Option<Node>), Current, After(Option<Node>) }

#[derive(Clone, PartialEq)]
pub(crate) struct Key { pub node: Node, pub column: Option<usize>, pub descending: bool, pub nulls_first: bool }

/// A query with its clauses in the order of their analysis.
#[derive(Clone, PartialEq)]
pub(crate) struct Tree {
    pub recursive: bool,
    pub ctes: Vec<With>,
    pub body: Body,
    pub order: Vec<Key>,
    pub offset: Option<Node>,
    pub limit: Option<Node>,
    pub ties: bool,
    pub locks: Vec<String>,
    pub names: Vec<String>,
    pub types: Vec<(u32,i32)>,
    /// Whether columns are printed with their table.
    pub prefix: bool,
}

#[derive(Clone, PartialEq)]
pub(crate) struct With { pub name: String, pub columns: Vec<String>, pub materialized: Option<bool>, pub query: Tree }

#[derive(Clone, PartialEq)]
pub(crate) enum Body { Select(Box<Basic>), Values(Vec<Vec<Node>>), Set(Arm) }

#[derive(Clone, PartialEq)]
pub(crate) enum Arm { Leaf(Box<Tree>), Set { op: &'static str, all: bool, left: Box<Arm>, right: Box<Arm> } }

#[derive(Clone, PartialEq)]
pub(crate) struct Basic {
    /// The keys of DISTINCT ON; none for a plain DISTINCT.
    pub distinct: Option<Vec<Key>>,
    pub targets: Vec<Node>,
    pub from: Vec<From>,
    pub filter: Option<Node>,
    pub group: Vec<Node>,
    pub grouping: Vec<sql::Grouping>,
    pub group_distinct: bool,
    pub having: Option<Node>,
    pub windows: Vec<(String,Spec)>,
}

#[derive(Clone, PartialEq)]
pub(crate) enum From {
    Rel { source: Source, lateral: bool, alias: Option<String>, columns: String },
    Join { kind: JoinKind, left: Box<From>, right: Box<From>, using: Vec<String>, on: Option<Node> },
}

#[derive(Clone, PartialEq)]
pub(crate) enum Source { Name(String), Sample(String,Box<Sample>), Query(Box<Tree>), Calls { calls: Vec<Node>, lists: Vec<String>, together: bool, ordinality: bool } }

/// `TABLESAMPLE`: the method, its arguments and the seed.
#[derive(Clone, PartialEq)]
pub(crate) struct Sample { pub method: String, pub args: Vec<Node>, pub seed: Option<Node> }

/// A column as the query calls it, and as it's printed.
#[derive(Clone, PartialEq)]
struct Col { bound: String, shown: String, ty: u32, typmod: i32 }

/// A FROM entry in scope.
#[derive(Clone, PartialEq)]
struct Known { bound: String, space: String, shown: String, cols: Vec<Col>, row: (u32,String), lockable: bool }

#[derive(Clone, Default)]
struct Level {
    names: BTreeSet<String>,
    rels: Vec<Known>,
    visible: Vec<(String,Node)>,
    ctes: Vec<(String,Vec<Col>)>,
    /// USING columns that belong to the join itself, with how often.
    merged: BTreeMap<String,(usize,bool)>,
}

pub(crate) struct Reader<'a> {
    pub db: &'a Engine,
    pub facts: &'a literals::Literals,
    pub tokens: Vec<Token>,
    /// Relations whose alias only stands for their former name.
    pub renamed: BTreeSet<usize>,
    levels: Vec<Level>,
}

fn make(kind: Form, ty: u32) -> Node { Node { kind,ty,typmod: -1 } }

fn cast(how: How, explicit: bool, arg: Node, ty: u32, typmod: i32) -> Node {
    Node { kind: Form::Cast { how,explicit,arg: Box::new(arg) },ty,typmod }
}

impl<'a> Reader<'a> {
    pub fn new(db: &'a Engine, facts: &'a literals::Literals, tokens: Vec<Token>, renamed: BTreeSet<usize>) -> Reader<'a> {
        Reader { db,facts,tokens,renamed,levels: Vec::new() }
    }

    /// An expression that a definition stores, over the columns of `t` under
    /// each of the names: the one it uses and the one to print. `own` has the
    /// names its columns had then. `value` is what VALUE stands for in a domain.
    pub fn stored(&mut self, t: Option<&Table>, names: &[(&str,&str)], own: &[String], value: Option<u32>, e: &sql::Expr, target: Option<(u32,i32)>) -> Option<Node> {
        let mut level = Level::default();
        if let Some(t) = t {
            let space = self.db.space_name(t.schema).to_string();
            let cols: Vec<Col> = t.columns.iter().enumerate().map(|(n,c)| {
                let (ty,typmod) = column_type(t,n,c);
                Col { bound: own.get(n).unwrap_or(&c.name).clone(),shown: c.name.clone(),ty,typmod }
            }).collect();
            for (name,shown) in names {
                if names.len() == 1 {
                    level.visible = cols.iter().map(|c| (c.bound.clone(),Node { ty: c.ty,typmod: c.typmod,
                        kind: Form::Var { table: Some(shown.to_string()),name: Some(c.shown.clone()),level: 0,label: String::new() } })).collect();
                }
                level.rels.push(Known { bound: name.to_string(),space: space.clone(),shown: shown.to_string(),cols: cols.clone(),
                    row: (relations::row_type(t.oid),quote(&t.name)),lockable: false });
            }
        }
        if let Some(ty) = value { level.visible.push(("value".to_string(),make(Form::Keyword("VALUE".to_string()),ty))); }
        self.levels.push(level);
        let node = self.expr(e);
        self.levels.pop();
        let node = node?;
        match target {
            Some((16,_)) => self.coerce(node,16,false),
            Some((ty,typmod)) => {
                let node = self.coerce(node,ty,false)?;
                Some(self.sized(node,ty,typmod,false))
            }
            None if node.ty == UNKNOWN => self.coerce(node,TEXT,false),
            None => Some(node),
        }
    }

    fn token(&self, at: usize) -> Option<usize> { self.tokens.binary_search_by(|t| t.start.cmp(&at)).ok() }

    fn word(&self, n: usize) -> &str {
        match self.tokens.get(n).map(|t| &t.kind) {
            Some(TokenKind::Word { text,quoted: false }) => text,
            Some(TokenKind::Comma) => ",",
            Some(TokenKind::LParen) => "(",
            _ => "",
        }
    }

    /// What stands before the parentheses around the expression.
    fn opener(&self, e: &sql::Expr) -> &str {
        let Some(mut n) = self.token(bind::leftmost(e)) else { return ""; };
        while n > 0 {
            n = n.saturating_sub(1);
            let word = self.word(n);
            if !matches!(word,"(" | "row") { return word; }
        }
        ""
    }

    /// Whether the call at `at` separates its arguments by one of the words.
    fn worded(&self, at: usize, words: &[&str]) -> bool {
        let Some(n) = self.token(at) else { return false; };
        let mut depth = 0usize;
        for (i,t) in self.tokens.iter().enumerate().skip(n.saturating_add(1)) {
            match t.kind {
                TokenKind::LParen | TokenKind::LBracket => depth = depth.saturating_add(1),
                TokenKind::RParen | TokenKind::RBracket => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 { return false; }
                }
                _ if depth == 1 && words.contains(&self.word(i)) => return true,
                _ => {}
            }
        }
        false
    }

    /// A literal's value as text, in the form that its type prints.
    fn literal(&self, text: &str, ty: u32, explicit: bool) -> Option<Node> {
        if self.db.is_domain(ty) {
            let (base,typmod) = self.db.under(ty);
            let inner = self.sized(self.literal(text,base,false)?,base,typmod,false);
            return Some(cast(How::Domain,explicit,inner,ty,-1));
        }
        let user = self.db.objects.types.get(&ty).map(|t| matches!(t.kind,named::Data::Enum(_)));
        let shown = match (ty,user) {
            (TEXT | 1042 | 1043 | 19 | 18 | UNKNOWN,_) | (_,Some(true)) => text.to_string(),
            (2205,_) => self.db.reg_name(2205,self.db.reg_oid("regclass",text)?),
            (_,None) if self.db.element_of(ty) < 16384 => {
                let value = types::parse_in(resolve::plain(ty)?,text,self.db.clock().ok()?).ok()?;
                match value { Value::Bool(b) => b.to_string(), v => types::format_text(&v)? }
            }
            _ => return None,
        };
        Some(make(Form::Const(shown),ty))
    }

    /// PostgreSQL's `coerce_type`.
    fn coerce(&self, n: Node, ty: u32, explicit: bool) -> Option<Node> {
        if n.ty == ty || ty == UNKNOWN { return Some(n); }
        // The cast goes under a COLLATE.
        if let Form::Collate(arg,name) = n.kind {
            let arg = self.coerce(*arg,ty,explicit)?;
            let typmod = arg.typmod;
            return Some(Node { kind: Form::Collate(Box::new(arg),name),ty,typmod });
        }
        if n.ty == UNKNOWN {
            match &n.kind {
                Form::Const(s) => return self.literal(s,ty,explicit),
                Form::Null if !self.db.is_domain(ty) => return Some(make(Form::Null,ty)),
                Form::Null => {}
                _ => return None,
            }
        }
        if self.db.is_domain(ty) {
            let (base,typmod) = self.db.under(ty);
            let inner = self.coerce(n,base,false)?;
            return Some(cast(How::Domain,explicit,self.sized(inner,base,typmod,false),ty,-1));
        }
        if ty == RECORD { return Some(n); }
        if n.ty == RECORD { return None; }
        let (how,_) = self.db.pathway(n.ty,ty)?;
        Some(cast(how,explicit,n,ty,-1))
    }

    /// PostgreSQL's `coerce_type_typmod`.
    fn sized(&self, n: Node, ty: u32, typmod: i32, explicit: bool) -> Node {
        if n.typmod == typmod { return n; }
        let how = if typmod < 0 { How::Relabel } else if self.db.element_of(ty) != 0 { How::Array } else { How::Function };
        cast(how,explicit,n,ty,typmod)
    }

    fn every(&self, nodes: Vec<Node>, types: &[u32]) -> Option<Vec<Node>> {
        nodes.into_iter().zip(types).map(|(n,&t)| self.coerce(n,t,false)).collect()
    }

    /// Bring the nodes to the type that PostgreSQL finds for all of them.
    fn alike(&self, nodes: Vec<Node>) -> Option<(Vec<Node>,u32,i32)> {
        let types: Vec<u32> = nodes.iter().map(|n| n.ty).collect();
        let ty = self.db.common(&types)?;
        let nodes = nodes.into_iter().map(|n| self.coerce(n,ty,false)).collect::<Option<Vec<_>>>()?;
        let first = nodes.first().map_or(-1,|n| n.typmod);
        let typmod = if nodes.iter().all(|n| n.typmod == first) { first } else { -1 };
        Some((nodes,ty,typmod))
    }

    /// A column definition list as a stored query shows it.
    fn definitions(&self, list: &[(sql::Ident,sql::TypeName)]) -> Option<String> {
        let mut parts = Vec::new();
        for (c,t) in list {
            let (ty,typmod) = self.target(t)?;
            parts.push(format!("{} {}",quote(&c.name),label(self.db,ty,typmod)?));
        }
        Some(format!("({})",parts.join(", ")))
    }

    fn target(&self, t: &sql::TypeName) -> Option<(u32,i32)> {
        let name = t.name.trim_end_matches("[]");
        let array = t.dimensions > 0 || name.len() < t.name.len();
        let known = if name == "refcursor" || name == "interval" && !t.modifiers.is_empty() { return None; }
            else { builtin::cast_alias(name).map(|a| a.1) };
        let (ty,typmod) = match known {
            Some(id) => (id,-1),
            None => {
                let (ty,max,domain) = match self.facts.cast(t.position) { Some(found) => found, None => self.db.expression_type(t).ok()? };
                let scalar = resolve::oid(ty.element().unwrap_or(ty));
                let typmod = bind::typmod_of(ty,max);
                if domain != 0 { (domain,-1) } else if let Type::Array(n) = ty { (if n >= 16384 { n } else { scalar },typmod) }
                else { (scalar,typmod) }
            }
        };
        Some((if array { self.db.array_over(ty) } else { ty },typmod)).filter(|t| t.0 != 0)
    }

    fn column(&self, table: Option<&str>, name: &str) -> Option<Node> {
        let whole = name == sql::WHOLE_ROW;
        let var = |r: &Known, c: Option<&Col>, level: usize| match c {
            Some(c) => Node { kind: Form::Var { table: Some(r.shown.clone()),name: Some(c.shown.clone()),level,label: String::new() },ty: c.ty,typmod: c.typmod },
            None => make(Form::Var { table: Some(r.shown.clone()),name: None,level,label: r.row.1.clone() },r.row.0),
        };
        let Some(table) = table else {
            for l in self.levels.iter().rev() {
                if let Some((_,n)) = l.visible.iter().find(|(v,_)| v == name) { return Some(n.clone()); }
            }
            return self.entry(name).map(|(level,r)| var(r,None,level));
        };
        let (level,r) = self.entry(table)?;
        if whole { return Some(var(r,None,level)); }
        let mut found = r.cols.iter().filter(|c| c.bound == name);
        let c = found.next()?;
        if found.next().is_some() { return None; }
        Some(var(r,Some(c),level))
    }

    /// `table.name` that no column answers to: the function `name` of the row.
    fn field_call(&mut self, table: &str, name: &str, at: usize) -> Option<Node> {
        if !self.db.has_user_function(name) { return None; }
        let row = sql::Expr { kind: ExprKind::Column { table: Some(table.to_string()),name: sql::WHOLE_ROW.to_string() },
            position: at,height: 1 };
        self.function(name,&[row],false,false,at,None)
    }

    fn entry(&self, table: &str) -> Option<(usize,&Known)> {
        let (space,name) = match table.rsplit_once('\0') { Some((s,n)) => (Some(s),n), None => (None,table) };
        for (level,l) in self.levels.iter().enumerate().rev() {
            if let Some(r) = l.rels.iter().find(|r| r.bound == table || r.bound == name && space == Some(r.space.as_str())) {
                return Some((level,r));
            }
        }
        None
    }

    fn list(&mut self, all: &[sql::Expr]) -> Option<Vec<Node>> { all.iter().map(|e| self.expr(e)).collect() }

    fn condition(&mut self, e: &sql::Expr) -> Option<Node> {
        let n = self.expr(e)?;
        self.coerce(n,16,false).filter(|n| self.db.under(n.ty).0 == 16)
    }

    /// A user operator, which its pin names.
    fn pinned_operator(&self, pin: &literals::Pin, args: Vec<Node>) -> Option<Node> {
        let o = self.db.objects.operators.get(&pin.operator)?;
        let types: Vec<u32> = pin.arguments.iter().map(|t| resolve::oid(*t)).collect();
        let shown = self.db.operator_shown(o);
        Some(make(Form::Op { symbol: written(&shown).into_owned(),args: self.every(args,&types)? },resolve::oid(pin.result)))
    }

    fn operator(&self, symbol: &str, left: Option<Node>, right: Node, at: Option<usize>) -> Option<Node> {
        let mut symbol = symbol.strip_prefix("pg_catalog.").unwrap_or(symbol).to_string();
        let kinds = (left.as_ref().map(|n| n.ty),right.ty);
        let args: Vec<Node> = left.into_iter().chain(Some(right)).collect();
        if let Some(noted) = at.and_then(|at| self.facts.call(at)) {
            return self.pinned_operator(&literals::Pin::read(noted)?,args);
        }
        if symbol.contains('.') {
            // An extension's operator written with its schema. A stored text may
            // name the one the extension has since left.
            let local = crate::extension_schemas::operator_parts(&symbol).1;
            crate::extension_schemas::member_operator(local,kinds.0,kinds.1)?;
            symbol = local.to_string();
        }
        if let Some((ext,types,result)) = crate::extension_schemas::operator_types(&symbol,kinds.0,kinds.1) {
            if self.db.extension_installed(ext) {
                let args = self.every(args,&types)?;
                let symbol = self.shown_operator(&symbol,&types);
                return Some(make(Form::Op { symbol,args },result));
            }
        }
        if let ([l,r],Some(_)) = (args.as_slice(),kinds.0) {
            if let (Form::Row(x),Form::Row(y)) = (&l.kind,&r.kind) { return self.rows(&symbol,x.clone(),y.clone()); }
        }
        let row = |ty: u32| ty == RECORD || self.db.row_fields(ty).is_some();
        if kinds.0.map_or(false,row) && row(kinds.1) {
            let found = self.db.builtin_operator(&symbol,Some(RECORD),RECORD)?;
            return Some(make(Form::Op { symbol,args },found.result));
        }
        let found = self.db.builtin_operator(&symbol,kinds.0,kinds.1)?;
        let args = self.every(args,&found.args)?;
        let symbol = self.shown_operator(&symbol,&found.args);
        let typmod = -1;
        Some(Node { kind: Form::Op { symbol,args },ty: found.result,typmod })
    }

    /// How an operator over arguments of these types is written.
    fn shown_operator(&self, symbol: &str, types: &[u32]) -> String {
        match types {
            [l,r] => self.db.extension_operator_shown(symbol,Some(*l),*r),
            _ => symbol.to_string(),
        }
    }

    /// Two rows compared by their fields.
    fn rows(&self, symbol: &str, left: Vec<Node>, right: Vec<Node>) -> Option<Node> {
        if left.len() != right.len() || left.is_empty() { return None; }
        let mut each = Vec::new();
        for (a,b) in left.into_iter().zip(right) { each.push(self.operator(symbol,Some(a),b,None)?); }
        if each.len() == 1 { return each.pop(); }
        Some(match symbol {
            "=" => make(Form::And(each),16),
            "<>" => make(Form::Or(each),16),
            _ => {
                let mut pairs = (Vec::new(),Vec::new());
                for e in each {
                    let Form::Op { args,.. } = e.kind else { return None; };
                    let mut args = args.into_iter();
                    pairs.0.push(args.next()?);
                    pairs.1.push(args.next()?);
                }
                make(Form::Rows { symbol: symbol.to_string(),left: pairs.0,right: pairs.1 },16)
            }
        })
    }

    /// `left op ANY (array)`.
    fn each(&self, symbol: &str, all: bool, left: Node, right: Node) -> Option<Node> {
        let element = if right.ty == UNKNOWN { UNKNOWN } else { Some(self.db.element_of(self.db.under(right.ty).0)).filter(|e| *e != 0)? };
        let added = crate::extension_schemas::operator_types(symbol,Some(left.ty),element).filter(|f| self.db.extension_installed(f.0));
        let (types,result) = match added {
            Some((_,types,result)) => (types.to_vec(),result),
            None => { let found = self.db.builtin_operator(symbol,Some(left.ty),element)?; (found.args,found.result) }
        };
        let array = self.db.array_over(*types.get(1)?);
        if array == 0 || result != 16 { return None; }
        let args = self.every(vec![left,right],&[*types.first()?,array])?;
        let symbol = self.shown_operator(symbol,&types);
        Some(make(Form::Each { symbol,all,args },16))
    }

    /// Whether a column of the running query is part of the node.
    fn varies(&self, n: &Node) -> bool {
        let here = self.levels.len().saturating_sub(1);
        let any = |v: &[Node]| v.iter().any(|n| self.varies(n));
        match &n.kind {
            Form::Var { level,.. } => *level == here,
            Form::Op { args,.. } | Form::Shaped(_,args) | Form::And(args) | Form::Or(args) | Form::Distinct(args) | Form::Each { args,.. }
                | Form::List(_,args) | Form::Array(args) | Form::Row(args) => any(args),
            Form::Call(c) => any(&c.args),
            Form::Cast { arg,.. } | Form::Not(arg) | Form::IsNull(arg,_) | Form::Is(arg,_) | Form::Field(arg,_) | Form::Collate(arg,_) => self.varies(arg),
            Form::Rows { left,right,.. } => any(left) || any(right),
            Form::Xml(pieces) => pieces.iter().any(|p| p.1.as_ref().map_or(false,|n| self.varies(n))),
            Form::Case { arg,whens,other } => arg.as_ref().map_or(false,|a| self.varies(a)) || self.varies(other) ||
                whens.iter().any(|(a,b)| self.varies(a) || self.varies(b)),
            Form::Get { base,axes } => self.varies(base) || axes.iter().any(|(a,b)|
                a.as_ref().map_or(false,|n| self.varies(n)) || b.iter().flatten().any(|n| self.varies(n))),
            Form::Query { test,.. } => any(test),
            Form::Const(_) | Form::Null | Form::Param | Form::Keyword(_) => false,
        }
    }

    fn within(&self, left: Node, list: Vec<Node>, negated: bool) -> Option<Node> {
        let symbol = if negated { "<>" } else { "=" };
        let (mut vars,fixed): (Vec<Node>,Vec<Node>) = list.iter().cloned().partition(|n| self.varies(n));
        let mut result = None;
        if fixed.len() > 1 {
            let types: Vec<u32> = std::iter::once(&left).chain(&fixed).map(|n| n.ty).collect();
            let ty = self.db.common(&types).filter(|t| *t != RECORD);
            if let Some((ty,array)) = ty.map(|t| (t,self.db.array_over(t))).filter(|t| t.1 != 0) {
                let items = fixed.into_iter().map(|n| self.coerce(n,ty,false)).collect::<Option<Vec<_>>>()?;
                result = Some(self.each(symbol,negated,left.clone(),make(Form::Array(items),array))?);
            } else { vars = list; }
        } else { vars = list; }
        for n in vars {
            let test = self.operator(symbol,Some(left.clone()),n,None)?;
            result = Some(match result {
                None => test,
                Some(r) => make(if negated { Form::And(vec![r,test]) } else { Form::Or(vec![r,test]) },16),
            });
        }
        result
    }

    /// AND and OR take in an operand of their kind on the left only.
    fn junction(&mut self, and: bool, left: &sql::Expr, right: &sql::Expr) -> Option<Node> {
        let l = self.condition(left)?;
        let r = self.condition(right)?;
        let mut all = match (l.kind,and) { (Form::And(v),true) | (Form::Or(v),false) => v, (kind,_) => vec![Node { kind,ty: l.ty,typmod: l.typmod }] };
        all.push(r);
        Some(make(if and { Form::And(all) } else { Form::Or(all) },16))
    }

    fn expr(&mut self, e: &sql::Expr) -> Option<Node> {
        let at = e.position;
        Some(match &e.kind {
            ExprKind::Null => make(Form::Null,UNKNOWN),
            ExprKind::Bool(b) => make(Form::Const(b.to_string()),16),
            ExprKind::String(s) => make(Form::Const(s.clone()),UNKNOWN),
            ExprKind::Number(s) => {
                let ty = if s.parse::<i32>().is_ok() { 23 } else if s.parse::<i64>().is_ok() { 20 } else { 1700 };
                self.literal(s,ty,false)?
            }
            ExprKind::Column { table,name } => match self.column(table.as_deref(),name) {
                Some(node) => node,
                None => self.field_call(table.as_deref()?,name,e.position)?,
            },
            ExprKind::Unary { op: UnaryOp::Not,operand } => make(Form::Not(Box::new(self.condition(operand)?)),16),
            ExprKind::Unary { op,operand } => {
                let right = self.expr(operand)?;
                let symbol = match op { UnaryOp::Minus => "-", UnaryOp::Plus => "+", UnaryOp::Other(s) => s, UnaryOp::Not => return None };
                self.operator(symbol,None,right,Some(at))?
            }
            ExprKind::Binary { op: BinaryOp::And,left,right } => self.junction(true,left,right)?,
            ExprKind::Binary { op: BinaryOp::Or,left,right } => self.junction(false,left,right)?,
            ExprKind::Binary { op,left,right } => {
                let (l,r) = (self.expr(left)?,self.expr(right)?);
                self.operator(op.symbol(),Some(l),r,Some(at))?
            }
            ExprKind::IsNull { operand,negated } => make(Form::IsNull(Box::new(self.expr(operand)?),*negated),16),
            ExprKind::IsBool { operand,value,negated } => {
                let text = match (value,negated) {
                    (Some(true),false) => "TRUE", (Some(true),true) => "NOT TRUE",
                    (Some(false),false) => "FALSE", (Some(false),true) => "NOT FALSE",
                    (None,false) => "UNKNOWN", (None,true) => "NOT UNKNOWN",
                };
                make(Form::Is(Box::new(self.condition(operand)?),text),16)
            }
            ExprKind::IsDistinctFrom { left,right,negated } => {
                let null = |e: &sql::Expr| matches!(e.kind,ExprKind::Null);
                if null(left) || null(right) {
                    let n = self.expr(if null(right) { left } else { right })?;
                    return Some(make(Form::IsNull(Box::new(n),!*negated),16));
                }
                let (l,r) = (self.expr(left)?,self.expr(right)?);
                let Form::Op { args,.. } = self.operator("=",Some(l),r,None)?.kind else { return None; };
                let test = make(Form::Distinct(args),16);
                if *negated { make(Form::Not(Box::new(test)),16) } else { test }
            }
            ExprKind::Between { operand,low,high,negated,symmetric } => {
                if self.facts.call(at).is_some() { return None; }
                let (x,a,b) = (self.expr(operand)?,self.expr(low)?,self.expr(high)?);
                let (from,to) = if *negated { ("<",">") } else { (">=","<=") };
                let test = |a: &Node,b: &Node| {
                    let both = vec![self.operator(from,Some(x.clone()),a.clone(),None)?,self.operator(to,Some(x.clone()),b.clone(),None)?];
                    Some(make(if *negated { Form::Or(both) } else { Form::And(both) },16))
                };
                let first = test(&a,&b)?;
                if !*symmetric { return Some(first); }
                let both = vec![first,test(&b,&a)?];
                make(if *negated { Form::And(both) } else { Form::Or(both) },16)
            }
            ExprKind::InList { operand,list,negated } => {
                if self.facts.call(at).is_some() { return None; }
                let left = self.expr(operand)?;
                let list = self.list(list)?;
                self.within(left,list,*negated)?
            }
            ExprKind::Like { operand,pattern,escape,negated,case_insensitive } => {
                let left = self.expr(operand)?;
                let mut right = self.expr(pattern)?;
                if let Some(e) = escape {
                    let e = self.expr(e)?;
                    right = self.call("like_escape",vec![right,e])?;
                }
                let symbol = match (negated,case_insensitive) { (false,false) => "~~", (true,false) => "!~~", (false,true) => "~~*", (true,true) => "!~~*" };
                self.operator(symbol,Some(left),right,Some(at))?
            }
            ExprKind::Cast { operand,type_name } => {
                let node = self.convert(operand,type_name)?;
                match &operand.kind {
                    ExprKind::Function { name,.. } if name == "#xmlserialize" => serialized(node)?,
                    _ => node,
                }
            }
            ExprKind::Case { operand,whens,else_result } => {
                let arg = match operand {
                    Some(e) => { let n = self.expr(e)?; Some(if n.ty == UNKNOWN { self.coerce(n,TEXT,false)? } else { n }) }
                    None => None,
                };
                let mut tests = Vec::new();
                let mut results = vec![match else_result { Some(e) => self.expr(e)?, None => make(Form::Null,UNKNOWN) }];
                for w in whens {
                    tests.push(match &arg {
                        None => self.condition(&w.condition)?,
                        Some(a) => {
                            let right = self.expr(&w.condition)?;
                            let Form::Op { mut args,.. } = self.operator("=",Some(make(Form::Param,a.ty)),right,None)?.kind else { return None; };
                            args.pop()?
                        }
                    });
                    results.push(self.expr(&w.result)?);
                }
                let (results,ty,typmod) = self.alike(results)?;
                let mut results = results.into_iter();
                let other = Box::new(results.next()?);
                Node { kind: Form::Case { arg: arg.map(Box::new),whens: tests.into_iter().zip(results).collect(),other },ty,typmod }
            }
            ExprKind::Scalar(q) => {
                let query = Box::new(self.inner(q)?);
                let (ty,typmod) = *query.types.first()?;
                Node { kind: Form::Query { link: Link::Scalar,test: Vec::new(),row: false,query },ty,typmod }
            }
            ExprKind::ArrayQuery(q) => {
                let query = Box::new(self.inner(q)?);
                let ty = query.types.first()?.0;
                let array = if self.db.element_of(ty) != 0 { ty } else { self.db.array_over(ty) };
                make(Form::Query { link: Link::Array,test: Vec::new(),row: false,query },array)
            }
            ExprKind::Exists(q) => make(Form::Query { link: Link::Exists,test: Vec::new(),row: false,query: Box::new(self.inner(q)?) },16),
            ExprKind::Quantified { operand,op,all,query } => {
                let left = self.expr(operand)?;
                let query = Box::new(self.inner(query)?);
                // `NOT IN` is the negation of `IN`, and `<> ALL` a test of its own.
                let written = self.token(at).map_or("",|n| if self.word(n) == "not" { self.word(n.saturating_add(1)) } else { self.word(n) });
                let not = *all && *op == BinaryOp::NotEq && !written.eq_ignore_ascii_case("all");
                let symbol = if not { "=" } else { op.symbol() };
                let (left,row) = match left.kind { Form::Row(v) => (v,true), kind => (vec![Node { kind,ty: left.ty,typmod: left.typmod }],false) };
                if left.len() != query.types.len() || row && !matches!(symbol,"=" | "<>") { return None; }
                let mut test = Vec::new();
                for (n,t) in left.into_iter().zip(&query.types) {
                    let Form::Op { args,.. } = self.operator(symbol,Some(n),make(Form::Param,t.0),None)?.kind else { return None; };
                    test.push(args.into_iter().next()?);
                }
                let link = if *all && !not { Link::All(symbol.to_string()) } else { Link::Any(symbol.to_string()) };
                let found = make(Form::Query { link,test,row,query },16);
                if not { make(Form::Not(Box::new(found)),16) } else { found }
            }
            ExprKind::Function { name,args,star,distinct,.. } => match self.function(name,args,*star,*distinct,at,None) {
                Some(node) => node,
                // `column(row)` for `row.column`.
                None => match args.as_slice() {
                    [sql::Expr { kind: ExprKind::Column { table: None,name: row },.. }] => self.column(Some(row),name)?,
                    _ => return None,
                },
            },
            ExprKind::Modified(f,options) => {
                let ExprKind::Function { name,args,star,distinct,.. } = &f.kind else { return None; };
                self.function(name,args,*star,*distinct,f.position,Some(options))?
            }
            _ => return None,
        })
    }

    fn convert(&mut self, operand: &sql::Expr, name: &sql::TypeName) -> Option<Node> {
        let (ty,typmod) = self.target(name)?;
        // An array literal passes the type on to its elements.
        if let (ExprKind::Function { name,args,.. },element) = (&operand.kind,self.db.element_of(ty)) {
            if name == "array" && element != 0 {
                let mut items = Vec::new();
                for e in args {
                    let n = if matches!(&e.kind,ExprKind::Function { name,.. } if name == "array") { return None; } else { self.expr(e)? };
                    let n = self.changed(n,element,typmod)?;
                    items.push(n);
                }
                return Some(Node { kind: Form::Array(items),ty,typmod });
            }
        }
        let n = self.expr(operand)?;
        self.changed(n,ty,typmod)
    }

    /// PostgreSQL's `coerce_to_target_type` for a cast that was written.
    fn changed(&self, n: Node, ty: u32, typmod: i32) -> Option<Node> {
        let before = n.ty;
        let mut n = self.coerce(n,ty,true)?;
        if self.db.is_domain(ty) || n.typmod == typmod { return Some(n); }
        if before != ty { if let Form::Cast { explicit,.. } = &mut n.kind { *explicit = false; } }
        Some(self.sized(n,ty,typmod,true))
    }

    /// A call of a built-in function that the parser inserts.
    fn call(&self, name: &str, args: Vec<Node>) -> Option<Node> {
        let types: Vec<u32> = args.iter().map(|n| n.ty).collect();
        let found = self.db.builtin_function(name,&types)?;
        let args = self.every(args,&found.args)?;
        Some(make(Form::Call(Box::new(Call { name: quote(name),args,names: Vec::new(),variadic: false,aggregate: false,distinct: false,
            star: false,within: false,order: Vec::new(),filter: None,over: None })),found.result))
    }

    fn shaped(&mut self, shape: Shape, name: &str, args: &[sql::Expr]) -> Option<Node> {
        let args = self.list(args)?;
        let types: Vec<u32> = args.iter().map(|n| n.ty).collect();
        let found = self.db.builtin_function(name,&types)?;
        // `substring(x from pattern)` is stored as an ordinary call.
        if matches!(shape,Shape::Substring) && found.args.get(1) == Some(&TEXT) { return self.call(name,args); }
        Some(make(Form::Shaped(shape,self.every(args,&found.args)?),found.result))
    }

    /// An argument of an SQL/XML form, as the type that the form takes it in.
    fn xml_arg(&mut self, arg: &sql::Expr, ty: u32) -> Option<Node> {
        let node = self.expr(arg)?;
        if ty == UNKNOWN { Some(node) } else { self.coerce(node,ty,false) }
    }

    /// The `#xml` calls that the parser makes, written back as SQL.
    fn xml_form(&mut self, name: &str, args: &[sql::Expr]) -> Option<Node> {
        const XML: u32 = 142;
        let word = |i: usize| match args.get(i).map(|a| &a.kind) { Some(ExprKind::String(s)) => Some(s.as_str()),_ => None };
        let column = |e: &sql::Expr| match &e.kind { ExprKind::Column { name,.. } => Some(name.clone()),_ => None };
        let mut pieces: Vec<(String,Option<Node>)> = Vec::new();
        let mut ty = XML;
        match name {
            "#xmlparse" => {
                let kept = if args.len() > 2 { " PRESERVE WHITESPACE)" } else { " STRIP WHITESPACE)" };
                pieces.push((format!("XMLPARSE({} ",word(0)?.to_uppercase()),Some(self.xml_arg(args.get(1)?,TEXT)?)));
                pieces.push((kept.to_string(),None));
            }
            "#xmlserialize" => {
                // `serialized` fills in the type.
                ty = TEXT;
                pieces.push((format!("XMLSERIALIZE({} ",word(0)?.to_uppercase()),Some(self.xml_arg(args.get(1)?,XML)?)));
                pieces.push((" AS text NO INDENT)".to_string(),None));
            }
            "#xmlelement" => {
                let count = match args.get(1).map(|a| &a.kind) { Some(ExprKind::Number(n)) => n.parse::<usize>().ok()?,_ => return None };
                let start = format!("XMLELEMENT(NAME {}",super::deparse::quote(word(0)?));
                let mut rest = args.get(2..)?.iter();
                pieces.push((start,None));
                for i in 0..count {
                    let (label,value) = (rest.next()?,rest.next()?);
                    let label = match &label.kind { ExprKind::String(s) => s.clone(),_ => column(value)? };
                    let lead = if i == 0 { ", XMLATTRIBUTES(".to_string() } else { format!(", ") };
                    pieces.push((lead,Some(self.xml_arg(value,UNKNOWN)?)));
                    pieces.push((format!(" AS {}",super::deparse::quote(&label)),None));
                }
                if count > 0 { pieces.push((")".to_string(),None)); }
                for content in rest { pieces.push((", ".to_string(),Some(self.xml_arg(content,UNKNOWN)?))); }
                pieces.push((")".to_string(),None));
            }
            "#xmlforest" => {
                for (i,pair) in args.chunks(2).enumerate() {
                    let value = pair.get(1)?;
                    let label = match &pair.first()?.kind { ExprKind::String(s) => s.clone(),_ => column(value)? };
                    let lead = if i == 0 { "XMLFOREST(" } else { ", " };
                    pieces.push((lead.to_string(),Some(self.xml_arg(value,UNKNOWN)?)));
                    pieces.push((format!(" AS {}",super::deparse::quote(&label)),None));
                }
                pieces.push((")".to_string(),None));
            }
            "#xmlpi" => {
                let start = format!("XMLPI(NAME {}",super::deparse::quote(word(0)?));
                pieces.push((start,None));
                if let Some(value) = args.get(1) { pieces.push((", ".to_string(),Some(self.xml_arg(value,TEXT)?))); }
                pieces.push((")".to_string(),None));
            }
            "#xmlroot" => {
                pieces.push(("XMLROOT(".to_string(),Some(self.xml_arg(args.first()?,XML)?)));
                let version = args.get(1)?;
                if matches!(version.kind,ExprKind::Null) {
                    pieces.push((", VERSION NO VALUE".to_string(),None));
                } else {
                    pieces.push((", VERSION ".to_string(),Some(self.xml_arg(version,TEXT)?)));
                }
                let standalone = match word(2)? {
                    "yes" => ", STANDALONE YES)",
                    "no" => ", STANDALONE NO)",
                    "novalue" => ", STANDALONE NO VALUE)",
                    _ => ")",
                };
                pieces.push((standalone.to_string(),None));
            }
            "#xmlexists" => {
                ty = 16;
                pieces.push(("XMLEXISTS((".to_string(),Some(self.xml_arg(args.first()?,TEXT)?)));
                pieces.push((") PASSING (".to_string(),Some(self.xml_arg(args.get(1)?,XML)?)));
                pieces.push(("))".to_string(),None));
            }
            "#xmlisdocument" => {
                let arg = self.xml_arg(args.first()?,XML)?;
                return Some(make(Form::Is(Box::new(arg),"DOCUMENT"),16));
            }
            "#xmlconcat" => {
                for (i,arg) in args.iter().enumerate() {
                    let lead = if i == 0 { "XMLCONCAT(" } else { ", " };
                    pieces.push((lead.to_string(),Some(self.xml_arg(arg,XML)?)));
                }
                pieces.push((")".to_string(),None));
            }
            _ => return None,
        }
        Some(make(Form::Xml(pieces),ty))
    }

    fn function(&mut self, name: &str, args: &[sql::Expr], star: bool, distinct: bool, at: usize, options: Option<&sql::Options>) -> Option<Node> {
        let next = self.token(at).map_or("",|n| self.word(n.saturating_add(1))).to_string();
        let here = self.token(at).map_or("",|n| self.word(n)).to_string();
        match name {
            name if name.starts_with("#xml") => return self.xml_form(name,args),
            "#collate" => {
                let ExprKind::String(name) = &args.get(1)?.kind else { return None; };
                let arg = self.expr(args.first()?)?;
                let name = self.db.collation_label(self.db.collation_oid(name).ok()?);
                let (ty,typmod) = (arg.ty,arg.typmod);
                return Some(Node { kind: Form::Collate(Box::new(arg),name),ty,typmod });
            }
            "#collation_for" => return Some(make(Form::Shaped(Shape::CollationFor,self.list(args)?),TEXT)),
            "array" => {
                let items = self.list(args)?;
                if items.is_empty() { return None; }
                let (items,ty,typmod) = self.alike(items)?;
                let array = if self.db.element_of(ty) != 0 { ty } else { self.db.array_over(ty) };
                return Some(Node { kind: Form::Array(items),ty: Some(array).filter(|a| *a != 0)?,typmod });
            }
            "row" => {
                if args.iter().any(|e| matches!(&e.kind,ExprKind::Column { name,.. } if name == sql::WHOLE_ROW)) { return None; }
                return Some(make(Form::Row(self.list(args)?),RECORD));
            }
            "coalesce" | "greatest" | "least" => {
                let args = self.list(args)?;
                let (args,ty,typmod) = self.alike(args)?;
                let word = match name { "coalesce" => "COALESCE", "greatest" => "GREATEST", _ => "LEAST" };
                return Some(Node { kind: Form::List(word,args),ty,typmod });
            }
            "nullif" => {
                let mut args = self.list(args)?.into_iter();
                let (l,r) = (args.next()?,args.next()?);
                let Form::Op { args,.. } = self.operator("=",Some(l),r,None)?.kind else { return None; };
                let ty = args.first()?.ty;
                return Some(make(Form::List("NULLIF",args),ty));
            }
            "grouping" => return Some(make(Form::List("GROUPING",self.list(args)?),23)),
            "current_time" | "current_timestamp" | "localtime" | "localtimestamp" if bind::now_precision(name,args).is_some() => {
                let (ty,n) = bind::now_precision(name,args)?;
                return Some(Node { kind: Form::Keyword(format!("{}({})",name.to_ascii_uppercase(),n)),ty: resolve::oid(ty),typmod: i32::try_from(n).ok()? });
            }
            "current_date" | "current_time" | "current_timestamp" | "localtime" | "localtimestamp" | "current_user" | "current_role"
                | "user" | "session_user" | "current_catalog" | "current_schema" if args.is_empty() && next != "(" => {
                let ty = match name { "current_date" => 1082, "current_time" => 1266, "current_timestamp" => 1184, "localtime" => 1083, "localtimestamp" => 1114, _ => 19 };
                return Some(make(Form::Keyword(name.to_ascii_uppercase()),ty));
            }
            "merge_action" | "make_interval" | "overlaps" | "normalize" | "is_normalized" => return None,
            "similar" | "!similar" => {
                let mut args = self.list(args)?.into_iter();
                let left = args.next()?;
                let pattern = self.call("similar_to_escape",args.collect())?;
                return self.operator(if name == "similar" { "~" } else { "!~" },Some(left),pattern,None);
            }
            "timezone" if here == "at" && args.len() == 2 => return self.shaped(Shape::Zone,name,args),
            "extract" => return self.shaped(Shape::Extract,name,args),
            "position" => return self.shaped(Shape::Position,name,args),
            "btrim" | "ltrim" | "rtrim" if here == "trim" => {
                return self.shaped(Shape::Trim(match name { "btrim" => "BOTH", "ltrim" => "LEADING", _ => "TRAILING" }),name,args);
            }
            "substring" if self.worded(at,&["similar"]) => return self.shaped(Shape::Similar,name,args),
            "substring" if self.worded(at,&["from","for"]) => return self.shaped(Shape::Substring,name,args),
            "overlay" if self.worded(at,&["placing"]) => return self.shaped(Shape::Overlay,name,args),
            _ => {}
        }
        if let Some(op) = name.strip_prefix("#any").or_else(|| name.strip_prefix("#all")) {
            let mut args = self.list(args)?.into_iter();
            let (l,r) = (args.next()?,args.next()?);
            return self.each(op,name.starts_with("#all"),l,r);
        }
        if let Some(axes) = name.strip_prefix("#get") { return self.subscript(axes,args); }
        if let Some(field) = name.strip_prefix("#field") {
            let arg = self.expr(args.first()?)?;
            if let Form::Var { table: Some(t),name: None,level,.. } = &arg.kind {
                let r = self.levels.get(*level)?.rels.iter().find(|r| r.shown == *t)?;
                let c = r.cols.iter().find(|c| c.bound == field)?;
                return Some(Node { kind: Form::Var { table: Some(t.clone()),name: Some(c.shown.clone()),level: *level,label: String::new() },ty: c.ty,typmod: c.typmod });
            }
            let f = self.db.row_columns(arg.ty)?.into_iter().find(|f| f.name == field)?;
            let ty = if f.domain != 0 { f.domain } else { resolve::oid(f.ty) };
            return Some(Node { kind: Form::Field(Box::new(arg),field.to_string()),ty,typmod: bind::typmod_of(f.ty,f.modifier) });
        }
        if name.starts_with('#') && !name.starts_with(sql::lexer::PIN) { return None; }
        self.plain(name,args,star,distinct,at,options)
    }

    fn subscript(&mut self, axes: &str, args: &[sql::Expr]) -> Option<Node> {
        let mut args = args.iter();
        let base = self.expr(args.next()?)?;
        let json = base.ty == 3802;
        let element = self.db.element_of(base.ty);
        if !json && element == 0 { return None; }
        let mut parts = Vec::new();
        for axis in axes.chars() {
            let mut take = |on: bool| -> Option<Option<Node>> {
                if !on { return Some(None); }
                let n = self.expr(args.next()?)?;
                let ty = if json && n.ty == UNKNOWN { TEXT } else { 23 };
                self.coerce(n,ty,false).map(Some)
            };
            let low = take(matches!(axis,'i' | 'b' | 'l'))?;
            let high = take(matches!(axis,'r' | 'b'))?;
            parts.push((low,if axis == 'i' { None } else { Some(high) }));
        }
        let slice = axes.contains(|c| c != 'i');
        if json && slice || slice && axes.contains('i') { return None; }
        let ty = if json || slice { base.ty } else { element };
        let typmod = base.typmod;
        Some(Node { kind: Form::Get { base: Box::new(base),axes: parts },ty,typmod })
    }

    fn plain(&mut self, name: &str, args: &[sql::Expr], star: bool, distinct: bool, at: usize, options: Option<&sql::Options>) -> Option<Node> {
        let mut nodes = Vec::new();
        let mut names = Vec::new();
        for e in args {
            let (label,e) = match &e.kind {
                ExprKind::Function { name,.. } if name == "\0variadic" => return None,
                ExprKind::Function { name,args,.. } if name.starts_with("\0named:") => (name.get(7..).map(str::to_string),args.first()?),
                _ => (None,e),
            };
            nodes.push(self.expr(e)?);
            names.push(label);
        }
        let mut order = Vec::new();
        let within = options.map_or(false,|o| o.within);
        for o in options.map(|o| o.order.as_slice()).unwrap_or_default() {
            let node = self.expr(&o.expr)?;
            order.push(key(node,None,o));
        }
        let direct = nodes.len();
        if within { nodes.extend(order.iter().map(|k| k.node.clone())); }
        let types: Vec<u32> = nodes.iter().map(|n| n.ty).collect();
        let settled = Some(name).filter(|n| n.starts_with(sql::lexer::PIN));
        if let Some(pin) = settled.and_then(|n| literals::Pin::read(n)).filter(|p| p.operator != 0) {
            return self.pinned_operator(&pin,nodes);
        }
        let (shown,types,result,pack,aggregate) = match self.facts.call(at).or(settled) {
            Some(noted) => {
                let pin = literals::Pin::read(noted)?;
                if !pin.order.is_empty() {
                    // The pin lists parameters; the arguments stay as written.
                    let mut types = vec![UNKNOWN; nodes.len()];
                    for (n,taken) in pin.order.iter().enumerate() {
                        if let Some(i) = taken { *types.get_mut(*i)? = resolve::oid(*pin.arguments.get(n)?); }
                    }
                    (self.db.reg_name(24,pin.oid),types,resolve::oid(pin.result),None,false)
                } else {
                    let mut types: Vec<u32> = pin.arguments.iter().map(|t| resolve::oid(*t)).collect();
                    if let Some(n) = pin.pack {
                        let last = *types.last()?;
                        let each = match self.db.element_of(last) { 0 => last, e => e };
                        types.truncate(n);
                        types.resize(nodes.len().max(n),each);
                    }
                    (self.db.reg_name(24,pin.oid),types,resolve::oid(pin.result),pin.pack,false)
                }
            }
            None => {
                if name.starts_with('#') || names.iter().any(Option::is_some) { return None; }
                let (space,local) = crate::extension_schemas::split(name);
                if star {
                    if name != "count" { return None; }
                    (quote(name),Vec::new(),20,None,true)
                } else {
                    // citext has a `replace` and the like of its own.
                    let own = self.db.extension_signature(local,&types).is_some_and(|(_,args,_)|
                        args.iter().zip(&types).all(|(a,t)| a == t || *t == UNKNOWN) && args.iter().any(|a| types.contains(a)));
                    let citext = Type::Citext.oid();
                    match self.db.builtin_function(name,&types).filter(|_| space.is_none() && !own) {
                        Some(_) if matches!(name,"min" | "max") && types == [citext] => (quote(name),vec![citext],citext,None,true),
                        Some(found) => (quote(name),found.args,found.result,found.pack,found.aggregate || found.window),
                        None => {
                            let (ext,args,result) = self.db.extension_signature(local,&types)?;
                            (self.db.extension_shown(ext,local),args,result,None,false)
                        }
                    }
                }
            }
        };
        if types.len() != nodes.len() { return None; }
        let given = nodes.clone();
        let mut nodes = self.every(nodes,&types)?;
        if !within {
            // A key that is also an argument is the argument, coerced.
            for k in &mut order {
                if let Some(n) = given.iter().position(|a| *a == k.node).and_then(|i| nodes.get(i)) { k.node = n.clone(); }
            }
        }
        if within {
            let sorted = nodes.split_off(direct.min(nodes.len()));
            for (k,n) in order.iter_mut().zip(sorted) { k.node = n; }
        }
        let mut variadic = false;
        if let Some(n) = pack {
            let rest = nodes.split_off(n.min(nodes.len()));
            let element = rest.first()?.ty;
            nodes.push(make(Form::Array(rest),self.db.array_over(element)));
            variadic = true;
        }
        let filter = match options.and_then(|o| o.filter.as_ref()) { Some(e) => Some(self.condition(e)?), None => None };
        let over = match options.and_then(|o| o.over.as_ref()) {
            Some(w) if w.direct => Some(Over::Name(w.base.as_ref()?.name.clone())),
            Some(w) => Some(Over::Spec(self.window(w)?)),
            None => None,
        };
        let names = if names.iter().any(Option::is_some) { names } else { Vec::new() };
        Some(make(Form::Call(Box::new(Call { name: shown,args: nodes,names,variadic,aggregate,distinct,star,within,order,filter,over })),result))
    }

    fn window(&mut self, w: &sql::Window) -> Option<Spec> {
        let partition = self.list(&w.partition)?;
        let mut order = Vec::new();
        for o in &w.order {
            let node = self.expr(&o.expr)?;
            order.push(key(node,None,o));
        }
        let frame = match &w.frame {
            Some(f) => {
                let range = f.unit.eq_ignore_ascii_case("range");
                let sort = order.first().map(|k| k.node.ty);
                let mut edge = |e: &sql::Edge| -> Option<Limit> {
                    let mut value = |e: &Option<sql::Expr>| -> Option<Option<Node>> {
                        let Some(e) = e else { return Some(None); };
                        let n = self.expr(e)?;
                        let ty = if !range { 20 } else if n.ty != UNKNOWN { n.ty }
                            else if matches!(sort,Some(1082 | 1083 | 1114 | 1184 | 1266 | 1186)) { 1186 } else { return None };
                        self.coerce(n,ty,false).map(Some)
                    };
                    Some(match e {
                        sql::Edge::Before(v) => Limit::Before(value(v)?),
                        sql::Edge::Current => Limit::Current,
                        sql::Edge::After(v) => Limit::After(value(v)?),
                    })
                };
                let (start,end) = (edge(&f.start)?,edge(&f.end)?);
                Some(Frame { unit: f.unit.to_ascii_uppercase(),start,end,exclude: f.exclude.to_ascii_uppercase() })
            }
            None => None,
        };
        Some(Spec { base: w.base.as_ref().map(|b| b.name.clone()),partition,order,frame })
    }

    /// A query inside an expression.
    fn inner(&mut self, s: &Select) -> Option<Tree> { self.read(s,true) }

    /// The names under which the FROM entries are printed: unlike each other
    /// and unlike those of the queries around.
    fn shown(&self, s: &Select) -> Vec<String> {
        let mut taken: BTreeSet<String> = self.levels.iter().flat_map(|l| l.names.iter().cloned()).collect();
        let mut out = Vec::new();
        for r in s.from.iter().flat_map(|f| f.tables()) {
            let real = !self.renamed.contains(&r.name.position) || r.derived.is_some() || r.function.is_some();
            let base = match &r.alias {
                Some(a) if real => a.clone(),
                None if r.derived.is_some() => "unnamed_subquery".to_string(),
                _ => r.name.name.clone(),
            };
            let mut name = base.clone();
            let mut n = 0usize;
            while !taken.insert(name.clone()) {
                n = n.saturating_add(1);
                name = format!("{}_{}",base,n);
            }
            out.push(name);
        }
        out
    }

    /// A query. `settle` gives literals that have no type yet the type text.
    pub fn read(&mut self, s: &Select, settle: bool) -> Option<Tree> {
        let shown = self.shown(s);
        let parent = !self.levels.is_empty();
        let tables = shown.len();
        self.levels.push(Level { names: shown.iter().cloned().collect(),..Level::default() });
        let mut ctes = Vec::new();
        for c in &s.ctes {
            if c.change.is_some() || c.search.is_some() || c.cycle.is_some() { return None; }
            if let (true,Some(set)) = (c.recursive,&c.query.set) {
                let first = self.read(&set.left,true)?;
                let cols = columns(&first,&c.columns);
                self.levels.last_mut()?.ctes.push((c.name.name.clone(),cols));
            }
            let query = self.read(&c.query,true)?;
            let cols = columns(&query,&c.columns);
            self.levels.last_mut()?.ctes.push((c.name.name.clone(),cols));
            ctes.push(With { name: c.name.name.clone(),columns: c.columns.iter().map(|c| c.name.clone()).collect(),materialized: c.materialized,query });
        }
        let mut written = Vec::new();
        let mut types = Vec::new();
        let body = if let Some(rows) = self.values(s) {
            let rows = self.table(&rows)?;
            types = rows.first()?.iter().map(|n| (n.ty,n.typmod)).collect();
            for (n,t) in types.iter_mut().enumerate() {
                written.push(format!("column{}",n.saturating_add(1)));
                if rows.iter().any(|r| r.get(n).map_or(true,|c| c.typmod != t.1)) { t.1 = -1; }
            }
            Body::Values(rows)
        } else if let Some(set) = &s.set {
            let (arm,found) = self.arms(set)?;
            types = found;
            let mut first = &arm;
            while let Arm::Set { left,.. } = first { first = left; }
            if let Arm::Leaf(t) = first { written = t.names.clone(); }
            Body::Set(arm)
        } else {
            let mut shown = shown.into_iter();
            let mut from = Vec::new();
            for f in &s.from {
                let before = self.levels.last()?.visible.clone();
                let (item,visible) = self.item(f,&mut shown)?;
                from.push(item);
                let level = self.levels.last_mut()?;
                level.visible = before;
                level.visible.extend(visible);
            }
            let level = self.levels.last()?;
            for (name,(times,real)) in &level.merged {
                if !real { continue; }
                // PostgreSQL gives every other column of that name another one.
                let all = level.rels.iter().flat_map(|r| &r.cols).filter(|c| c.shown == *name).count();
                if all != times.saturating_add(1) { return None; }
            }
            let mut targets = Vec::new();
            for item in &s.items {
                let SelectItem::Expr { expr,alias } = item else { return None; };
                let mut n = self.expr(expr)?;
                if settle && n.ty == UNKNOWN { n = self.coerce(n,TEXT,false)?; }
                written.push(alias.clone().unwrap_or_else(|| column_name(expr)));
                types.push((n.ty,n.typmod));
                targets.push(n);
            }
            let filter = match &s.filter { Some(e) => Some(self.condition(e)?), None => None };
            let mut group = Vec::new();
            for e in &s.group_by {
                let node = self.keyed(e,true,&targets,&written)?.0;
                if s.grouping.is_empty() && group.contains(&node) { continue; }
                group.push(node);
            }
            let having = match &s.having { Some(e) => Some(self.condition(e)?), None => None };
            let mut windows = Vec::new();
            for (name,w) in &s.windows { windows.push((name.name.clone(),self.window(w)?)); }
            let distinct = match &s.distinct {
                Some(on) => {
                    let mut keys = Vec::new();
                    for e in on {
                        let (node,_) = self.keyed(e,false,&targets,&written)?;
                        keys.push(Key { node,column: None,descending: false,nulls_first: false });
                    }
                    Some(keys)
                }
                None => None,
            };
            Body::Select(Box::new(Basic { distinct,targets,from,filter,group,grouping: s.grouping.clone(),group_distinct: s.group_distinct,having,windows }))
        };
        let mut order = Vec::new();
        for o in &s.order_by {
            let targets = match &body { Body::Select(b) => b.targets.as_slice(), _ => &[] };
            let (node,column) = self.keyed(&o.expr,false,targets,&written)?;
            let column = if matches!(body,Body::Set(_)) { Some(column?) } else { None };
            if matches!(body,Body::Values(_)) && column.is_none() && matches!(node.kind,Form::Param) {
                let name = Form::Var { table: Some("*VALUES*".to_string()),name: self.output(&o.expr,&written),level: 0,label: String::new() };
                order.push(key(make(name,node.ty),None,o));
                continue;
            }
            // A key that is there already adds nothing.
            if order.iter().any(|k: &Key| k.node == node && k.column == column && !matches!(node.kind,Form::Param)) { continue; }
            order.push(key(node,column,o));
        }
        let mut count = |e: &Option<sql::Expr>| -> Option<Option<Node>> {
            let Some(e) = e else { return Some(None); };
            let n = self.expr(e)?;
            if matches!(n.kind,Form::Null) { return Some(Some(n)); }
            self.coerce(n,20,false).map(Some)
        };
        let (offset,limit) = (count(&s.offset)?,count(&s.limit)?);
        let locks = self.locks(s)?;
        self.levels.pop();
        let names = written;
        if names.len() != types.len() { return None; }
        Some(Tree { recursive: s.ctes.iter().any(|c| c.recursive),ctes,body,order,offset,limit,ties: s.with_ties,locks,names,types,prefix: parent || tables != 1 })
    }

    fn output(&self, e: &sql::Expr, names: &[String]) -> Option<String> {
        match &e.kind {
            ExprKind::Column { table: None,name } => names.iter().find(|n| *n == name).cloned(),
            ExprKind::Number(n) => names.get(n.parse::<usize>().ok()?.checked_sub(1)?).cloned(),
            _ => None,
        }
    }

    /// A key of GROUP BY, ORDER BY or DISTINCT ON, which can name an output
    /// column or give its number, and which one that is.
    fn keyed(&mut self, e: &sql::Expr, group: bool, targets: &[Node], names: &[String]) -> Option<(Node,Option<usize>)> {
        let input = |r: &Self,name: &str| r.levels.last().map_or(false,|l| l.visible.iter().any(|v| v.0 == name));
        let place = match &e.kind {
            ExprKind::Column { table: None,name } if !(group && input(self,name)) => names.iter().position(|n| n == name),
            ExprKind::Number(n) => Some(n.parse::<usize>().ok()?.checked_sub(1)?),
            _ => None,
        };
        match place {
            Some(n) => Some((targets.get(n).cloned().unwrap_or_else(|| make(Form::Param,TEXT)),Some(n))),
            None => Some((self.expr(e)?,None)),
        }
    }

    fn locks(&self, s: &Select) -> Option<Vec<String>> {
        let rels = &self.levels.last()?.rels;
        let mut held: BTreeMap<usize,(u8,bool,bool)> = BTreeMap::new();
        for l in &s.locks {
            let mut places = Vec::new();
            for t in &l.targets { places.push(rels.iter().position(|r| r.bound == t.name)?); }
            if places.is_empty() { places = rels.iter().enumerate().filter(|(_,r)| r.lockable).map(|(n,_)| n).collect(); }
            for n in places {
                let have = held.entry(n).or_insert((0,false,false));
                *have = (have.0.max(u8::try_from(l.strength).ok()?),have.1 || l.nowait,have.2 || l.skip);
            }
        }
        held.into_iter().map(|(n,(strength,nowait,skip))| Some(format!(" FOR {} OF {}{}",
            match strength { 0 => "KEY SHARE", 1 => "SHARE", 2 => "NO KEY UPDATE", _ => "UPDATE" },quote(&rels.get(n)?.shown),
            if nowait { " NOWAIT" } else if skip { " SKIP LOCKED" } else { "" }))).collect()
    }

    /// The rows of a VALUES list, which the parser turns into SELECTs.
    fn values<'s>(&self, s: &'s Select) -> Option<Vec<&'s [SelectItem]>> {
        if let Some(set) = &s.set {
            let rest = set.rows.as_ref()?;
            return Some([&set.left,&set.right].into_iter().chain(rest).map(|r| r.items.as_slice()).collect());
        }
        let first = match s.items.first()? { SelectItem::Expr { expr,alias: Some(a) } if a == "column1" => expr, _ => return None };
        (s.from.is_empty() && self.opener(first).eq_ignore_ascii_case("values")).then(|| vec![s.items.as_slice()])
    }

    fn table(&mut self, rows: &[&[SelectItem]]) -> Option<Vec<Vec<Node>>> {
        let mut out: Vec<Vec<Node>> = Vec::new();
        for row in rows {
            let mut nodes = Vec::new();
            for item in row.iter() {
                let SelectItem::Expr { expr,.. } = item else { return None; };
                nodes.push(self.expr(expr)?);
            }
            out.push(nodes);
        }
        for n in 0..out.first()?.len() {
            let types = out.iter().map(|r| r.get(n).map(|c| c.ty)).collect::<Option<Vec<_>>>()?;
            let ty = self.db.common(&types)?;
            for r in &mut out {
                let c = r.get_mut(n)?;
                *c = self.coerce(c.clone(),ty,false)?;
            }
        }
        Some(out)
    }

    /// The arms of a set operation, with the types of its columns. A literal
    /// without a type takes that of its column in the other arm.
    fn arms(&mut self, set: &sql::Compound) -> Option<(Arm,Vec<(u32,i32)>)> {
        let (mut left,a) = self.arm(&set.left)?;
        let (mut right,b) = self.arm(&set.right)?;
        if a.len() != b.len() { return None; }
        let mut types = Vec::new();
        for (x,y) in a.iter().zip(&b) {
            let ty = self.db.common(&[x.0,y.0])?;
            types.push((ty,if x == y { x.1 } else { -1 }));
        }
        for arm in [&mut left,&mut right] {
            let Arm::Leaf(tree) = arm else { continue; };
            let Body::Select(basic) = &mut tree.body else { continue; };
            for (n,t) in basic.targets.iter_mut().zip(&types) {
                if n.ty == UNKNOWN { *n = self.coerce(n.clone(),t.0,false)?; }
            }
        }
        let op = match set.op.name() { "UNION" => "UNION", "INTERSECT" => "INTERSECT", "EXCEPT" => "EXCEPT", _ => return None };
        Some((Arm::Set { op,all: set.all,left: Box::new(left),right: Box::new(right) },types))
    }

    fn arm(&mut self, s: &Select) -> Option<(Arm,Vec<(u32,i32)>)> {
        let simple = s.ctes.is_empty() && s.order_by.is_empty() && s.limit.is_none() && s.offset.is_none() && s.locks.is_empty();
        if let (Some(set),true) = (&s.set,simple) {
            if self.values(s).is_none() { return self.arms(set); }
        }
        let tree = self.read(s,false)?;
        let types = tree.types.clone();
        Some((Arm::Leaf(Box::new(tree)),types))
    }

    fn item(&mut self, f: &sql::FromItem, shown: &mut std::vec::IntoIter<String>) -> Option<(From,Vec<(String,Node)>)> {
        let around = self.levels.last()?.visible.clone();
        let (mut left,mut visible) = self.source(&f.first,shown)?;
        for j in &f.joins {
            let level = self.levels.last_mut()?;
            level.visible = around.clone();
            level.visible.extend(visible.iter().cloned());
            let (right,other) = self.source(&j.table,shown)?;
            let names: Vec<String> = match &j.condition {
                JoinCondition::Using(ids) => ids.iter().map(|i| i.name.clone()).collect(),
                JoinCondition::Natural => visible.iter().filter(|(n,_)| other.iter().any(|(o,_)| o == n)).map(|(n,_)| n.clone()).collect(),
                _ => Vec::new(),
            };
            let mut merged = Vec::new();
            for name in &names {
                let l = visible.iter().find(|(n,_)| n == name)?.1.clone();
                let r = other.iter().find(|(n,_)| n == name)?.1.clone();
                for n in [&l,&r] { if !matches!(&n.kind,Form::Var { name: Some(v),.. } if v == name) { return None; } }
                let ty = self.db.common(&[l.ty,r.ty])?;
                let typmod = if l.ty == r.ty && l.typmod == r.typmod { l.typmod } else { -1 };
                let same = |n: &Node| n.ty == ty && n.typmod == typmod;
                let own = match j.kind {
                    JoinKind::Inner if same(&l) => Some(l),
                    JoinKind::Inner if same(&r) => Some(r),
                    JoinKind::Left if same(&l) => Some(l),
                    JoinKind::Right if same(&r) => Some(r),
                    _ => None,
                };
                let level = self.levels.len().saturating_sub(1);
                let count = self.levels.last_mut()?.merged.entry(name.clone()).or_insert((0,false));
                *count = (count.0.saturating_add(1),count.1 || own.is_none());
                merged.push((name.clone(),own.unwrap_or_else(|| Node {
                    kind: Form::Var { table: None,name: Some(name.clone()),level,label: String::new() },ty,typmod })));
            }
            let rest = |v: Vec<(String,Node)>| v.into_iter().filter(|(n,_)| !names.contains(n)).collect::<Vec<_>>();
            let mut now = merged;
            now.extend(rest(visible));
            now.extend(rest(other));
            visible = now;
            let on = match &j.condition {
                JoinCondition::On(e) => {
                    self.levels.last_mut()?.visible = visible.clone();
                    Some(self.condition(e)?)
                }
                _ => None,
            };
            left = From::Join { kind: j.kind,left: Box::new(left),right: Box::new(right),using: names,on };
        }
        Some((left,visible))
    }

    fn source(&mut self, r: &TableRef, shown: &mut std::vec::IntoIter<String>) -> Option<(From,Vec<(String,Node)>)> {
        if let Some(item) = &r.nested { return self.item(item,shown); }
        let shown = shown.next()?;
        let bound = r.alias.as_ref().unwrap_or(&r.name.name).clone();
        let alias = Some(shown.clone());
        let mut space = String::new();
        let mut row = (RECORD,String::new());
        let mut lockable = false;
        let list = |cols: &[Col]| format!("({})",cols.iter().map(|c| quote(&c.shown)).collect::<Vec<_>>().join(", "));
        let (from,cols) = if let Some(q) = &r.derived {
            // Only LATERAL lets the query see its neighbours.
            let saved = if r.lateral { None } else {
                let level = self.levels.last_mut()?;
                Some((std::mem::take(&mut level.rels),std::mem::take(&mut level.visible)))
            };
            let tree = self.read(q,true)?;
            if let Some((rels,visible)) = saved {
                let level = self.levels.last_mut()?;
                level.rels = rels;
                level.visible = visible;
            }
            lockable = true;
            let mut cols = columns(&tree,&r.columns);
            let mut seen = BTreeSet::new();
            let mut twice = false;
            for c in &mut cols {
                let base = c.shown.clone();
                let mut n = 0usize;
                while !seen.insert(c.shown.clone()) {
                    twice = true;
                    n = n.saturating_add(1);
                    c.shown = format!("{}_{}",base,n);
                }
            }
            let columns = if twice || !r.columns.is_empty() { list(&cols) } else { String::new() };
            (From::Rel { source: Source::Query(Box::new(tree)),lateral: r.lateral,alias,columns },cols)
        } else if let Some((expr,ordinality)) = &r.function {
            let mut calls = Vec::new();
            for e in std::iter::once(expr).chain(&r.rows_from) { calls.push(self.expr(e)?); }
            let cols: Vec<Col> = self.facts.function(expr.position)?.iter().map(|(name,ty,typmod)|
                Col { bound: name.clone(),shown: name.clone(),ty: *ty,typmod: *typmod }).collect();
            if let [c] = cols.as_slice() { row = (c.ty,String::new()); }
            let mut lists = Vec::new();
            for own in &r.item_columns { lists.push(if own.is_empty() { String::new() } else { self.definitions(own)? }); }
            let mut together = !r.rows_from.is_empty();
            let mut columns = if r.column_types.is_empty() { list(&cols) } else {
                let own: Vec<_> = r.columns.iter().cloned().zip(r.column_types.iter().cloned()).collect();
                self.definitions(&own)?
            };
            // The list of a function that stands alone follows the alias.
            if !together && lists.first().map_or(false,|l| !l.is_empty()) {
                columns = lists.pop()?;
                together = false;
            }
            (From::Rel { source: Source::Calls { calls,lists,together,ordinality: *ordinality },lateral: r.lateral,alias,columns },cols)
        } else if let Some(cols) = self.cte(r) {
            let mut cols = cols;
            for (c,a) in cols.iter_mut().zip(&r.columns) { *c = Col { bound: a.name.clone(),shown: a.name.clone(),..c.clone() }; }
            let columns = if r.columns.is_empty() { String::new() } else { list(&cols) };
            let alias = alias.filter(|a| r.alias.is_some() || *a != r.name.name);
            (From::Rel { source: Source::Name(quote(&r.name.name)),lateral: false,alias,columns },cols)
        } else {
            let t = self.db.lookup(&r.name).ok()?;
            space = self.db.space_name(t.schema).to_string();
            lockable = true;
            let clash = self.levels.iter().any(|l| l.ctes.iter().any(|c| c.0 == t.name));
            let mut name = if self.db.visible(t.oid) && !clash { quote(&t.name) } else { format!("{}.{}",quote(&space),quote(&t.name)) };
            row = (relations::row_type(t.oid),name.clone());
            if r.only { name = format!("ONLY {}",name); }
            let mut cols = Vec::new();
            for (n,c) in t.columns.iter().enumerate() {
                let given = r.columns.get(n).map(|c| c.name.clone());
                let bound = given.clone().or_else(|| r.known.get(n).cloned()).unwrap_or_else(|| c.name.clone());
                let (ty,typmod) = column_type(t,n,c);
                cols.push(Col { bound,shown: given.unwrap_or_else(|| c.name.clone()),ty,typmod });
            }
            let changed = cols.iter().zip(&t.columns).any(|(a,b)| a.shown != b.name);
            let columns = if changed { list(&cols) } else { String::new() };
            let written = r.alias.is_some() && !self.renamed.contains(&r.name.position);
            let alias = alias.filter(|a| written || changed || *a != t.name);
            let source = match &r.sample {
                None => Source::Name(name),
                Some(s) => {
                    let mut args = Vec::new();
                    for e in &s.args { let n = self.expr(e)?; args.push(self.coerce(n,700,false)?); }
                    let seed = match &s.repeatable { Some(e) => { let n = self.expr(e)?; Some(self.coerce(n,701,false)?) } None => None };
                    Source::Sample(name,Box::new(Sample { method: quote(&s.method.name),args,seed }))
                }
            };
            (From::Rel { source,lateral: false,alias,columns },cols)
        };
        let level = self.levels.len().saturating_sub(1);
        let visible = cols.iter().map(|c| (c.bound.clone(),Node { kind: Form::Var { table: Some(shown.clone()),name: Some(c.shown.clone()),level,label: String::new() },
            ty: c.ty,typmod: c.typmod })).collect();
        self.levels.last_mut()?.rels.push(Known { bound,space,shown,cols,row,lockable });
        Some((from,visible))
    }

    fn cte(&self, r: &TableRef) -> Option<Vec<Col>> {
        if r.name.schema.is_some() { return None; }
        self.levels.iter().rev().find_map(|l| l.ctes.iter().rev().find(|c| c.0 == r.name.name)).map(|c| c.1.clone())
    }
}

/// The type and modifier of the table's column `n`, counted from zero.
pub(crate) fn column_type(t: &Table, n: usize, c: &ColumnDef) -> (u32,i32) {
    if crate::builtin_domains::is(c.domain) { return (crate::builtin_domains::wire_oid(c.domain,c.ty.element().is_some()),-1); }
    if c.domain != 0 { return (c.domain,-1); }
    let wire = i16::try_from(n.saturating_add(1)).ok().and_then(|n| wire(t.oid,n)).map(|w| w.0);
    (wire.unwrap_or_else(|| resolve::oid(c.ty)),c.typmod())
}

fn key(node: Node, column: Option<usize>, o: &sql::OrderItem) -> Key {
    Key { node,column,descending: o.descending,nulls_first: o.nulls_first.unwrap_or(o.descending) }
}

/// The columns of a query as others see them, renamed by an alias list.
fn columns(t: &Tree, names: &[sql::Ident]) -> Vec<Col> {
    t.names.iter().zip(&t.types).enumerate().map(|(n,(name,(ty,typmod)))| {
        let name = names.get(n).map_or(name,|i| &i.name).clone();
        Col { bound: name.clone(),shown: name,ty: *ty,typmod: *typmod }
    }).collect()
}

/// `XMLSERIALIZE` under the cast that the parser puts over it. The type is
/// part of the form, and only one with a modifier is also written as a cast.
fn serialized(node: Node) -> Option<Node> {
    fn typed(node: &mut Node, name: &str) -> Option<()> {
        match &mut node.kind {
            Form::Xml(pieces) => pieces.last_mut()?.0 = format!(" AS {} NO INDENT)",name),
            Form::Cast { arg,.. } => typed(arg,name)?,
            _ => return None,
        }
        Some(())
    }
    fn form(node: Node) -> Option<Node> {
        match node.kind {
            Form::Cast { arg,.. } => form(*arg),
            _ => Some(node),
        }
    }
    let (ty,typmod) = (node.ty,node.typmod);
    let name = builtin::format_type(ty,Some(i64::from(typmod)))?;
    let mut node = node;
    typed(&mut node,&name)?;
    if typmod != -1 { return Some(node); }
    let mut inner = form(node)?;
    inner.ty = ty;
    Some(inner)
}

/// A type as `format_type` prints it.
pub(crate) fn label(db: &Engine, ty: u32, typmod: i32) -> Option<String> {
    match db.element_of(ty) {
        0 => {}
        e => return Some(format!("{}[]",label(db,e,typmod)?)),
    }
    if let Some(name) = db.extension_type_label(ty) { return Some(name); }
    if ty >= 16384 {
        if let Some(name) = db.type_label(ty) { return Some(name); }
        let t = db.tables.values().find(|t| relations::row_type(t.oid) == ty)?;
        return Some(if db.visible(t.oid) { quote(&t.name) } else { format!("{}.{}",quote(db.space_name(t.schema)),quote(&t.name)) });
    }
    builtin::format_type(ty,Some(i64::from(typmod)))
}
