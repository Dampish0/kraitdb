//! Prints a query in PostgreSQL's layout, from the tree that `query_tree`
//! reads.

use super::*;
use super::query_tree::*;
use super::resolve::{How,UNKNOWN};
use sql::JoinKind;

/// The step of the indentation, and how far it goes before it starts over.
const STEP: usize = 8;
const LIMIT: usize = 40;

/// The node around a node, as far as parentheses depend on it.
#[derive(Clone, Copy)]
enum Around<'a> { Op(&'a str,bool,bool), And, Or, Not, Other }

pub(crate) struct Printer<'a> {
    pub db: &'a Engine,
    /// Leave out the parentheses that the grammar doesn't need.
    pub pretty: bool,
    pub out: String,
    level: usize,
    prefix: bool,
    /// Whether a sort key is printed, whose names can be output columns.
    sorting: bool,
    names: Vec<String>,
    targets: Vec<Node>,
}

/// A name that PostgreSQL's literals can carry.
fn literal(s: &str) -> String { format!("'{}'",s.replace('\'',"''")) }

fn precedence(symbol: &str) -> u8 { match symbol { "+" | "-" => 1, "*" | "/" | "%" => 2, _ => 0 } }

impl<'a> Printer<'a> {
    pub fn new(db: &'a Engine, pretty: bool) -> Printer<'a> {
        Printer { db,pretty,out: String::new(),level: 0,prefix: false,sorting: false,names: Vec::new(),targets: Vec::new() }
    }

    /// Where the lines of a query that another statement holds begin.
    pub fn indent(&mut self, level: usize) { self.level = level; }

    /// One expression on its own. `prefix` puts the relation before every column.
    pub fn alone(&mut self, e: &Node, prefix: bool) -> Option<()> {
        self.prefix = prefix;
        self.expr(e,false)
    }

    fn put(&mut self, s: &str) { self.out.push_str(s); }

    fn trim(&mut self) {
        let n = self.out.trim_end_matches(' ').len();
        self.out.truncate(n);
    }

    /// PostgreSQL's `appendContextKeyword`: a new line for `word`, with the
    /// change of the level before and after it.
    fn line(&mut self, word: &str, before: isize, after: isize, plus: usize) {
        self.level = self.level.saturating_add_signed(before);
        self.trim();
        let level = self.level;
        let deep = if level < LIMIT { level } else {
            LIMIT.saturating_add(level.saturating_sub(LIMIT) / 4) % LIMIT
        };
        self.out.push('\n');
        self.out.push_str(&" ".repeat(deep.saturating_add(plus)));
        self.out.push_str(word);
        self.level = self.level.saturating_add_signed(after);
    }

    fn open(&mut self) { if !self.pretty { self.put("("); } }
    fn close(&mut self) { if !self.pretty { self.put(")"); } }

    fn label(&self, ty: u32, typmod: i32) -> Option<String> { label(self.db,ty,typmod) }

    /// Print an item of a list where each one begins a line.
    fn item(&mut self, first: bool, print: impl FnOnce(&mut Self) -> Option<()>) -> Option<()> {
        let before = std::mem::take(&mut self.out);
        let done = print(self);
        let item = std::mem::replace(&mut self.out,before);
        done?;
        if item.starts_with('\n') { self.trim(); }
        else if !first { self.line("",-8,8,4); }
        self.put(&item);
        Some(())
    }

    /// A query. `names` are those of the columns that it's printed for, and
    /// `seen` tells whether its own ones can be seen from outside.
    pub fn query(&mut self, t: &Tree, names: Option<&[String]>, seen: bool) -> Option<()> {
        let level = self.level;
        let prefix = std::mem::replace(&mut self.prefix,t.prefix);
        let sorting = std::mem::replace(&mut self.sorting,false);
        let shown = names.unwrap_or(&t.names).to_vec();
        if shown.len() != t.types.len() { return None; }
        let old = std::mem::replace(&mut self.names,shown);
        let targets = std::mem::replace(&mut self.targets,match &t.body { Body::Select(b) => b.targets.clone(), _ => Vec::new() });
        let done = self.whole(t,names,seen);
        self.level = level;
        self.prefix = prefix;
        self.sorting = sorting;
        self.names = old;
        self.targets = targets;
        done
    }

    fn whole(&mut self, t: &Tree, names: Option<&[String]>, seen: bool) -> Option<()> {
        if !t.ctes.is_empty() {
            self.level = self.level.saturating_add(STEP);
            self.put(if t.recursive { " WITH RECURSIVE " } else { " WITH " });
            for (n,c) in t.ctes.iter().enumerate() {
                if n > 0 { self.put(", "); }
                self.put(&quote(&c.name));
                if !c.columns.is_empty() {
                    let list: Vec<String> = c.columns.iter().map(|c| quote(c)).collect();
                    self.put(&format!("({})",list.join(", ")));
                }
                self.put(match c.materialized { None => " AS (", Some(true) => " AS MATERIALIZED (", Some(false) => " AS NOT MATERIALIZED (" });
                self.line("",0,0,0);
                self.query(&c.query,None,true)?;
                self.line("",0,0,0);
                self.put(")");
            }
            self.line("",-8,0,0);
        }
        match &t.body {
            Body::Select(b) => {
                self.level = self.level.saturating_add(STEP);
                self.put(" ");
                self.basic(b,seen)?;
            }
            Body::Values(rows) => {
                self.level = self.level.saturating_add(STEP);
                self.put(" ");
                if self.names == t.names { self.rows(rows)?; } else {
                    self.put("SELECT");
                    for (n,(own,name)) in t.names.iter().zip(self.names.clone()).enumerate() {
                        self.put(if n > 0 { ", " } else { " " });
                        self.item(n == 0,|p| {
                            if p.prefix { p.put("\"*VALUES*\"."); }
                            p.put(own);
                            if *own != name { p.put(&format!(" AS {}",quote(&name))); }
                            Some(())
                        })?;
                    }
                    self.line(" FROM ",-8,8,2);
                    self.put("(");
                    self.rows(rows)?;
                    self.put(") \"*VALUES*\"");
                }
            }
            Body::Set(arm) => self.arm(arm,names,seen)?,
        }
        if !t.order.is_empty() {
            self.line(" ORDER BY ",-8,8,1);
            self.order(&t.order)?;
        }
        if let Some(n) = &t.offset {
            self.line(" OFFSET ",-8,8,0);
            self.expr(n,false)?;
        }
        if let Some(n) = &t.limit {
            if t.ties {
                self.line(" FETCH FIRST ",-8,8,0);
                self.put("(");
                self.expr(n,false)?;
                self.put(") ROWS WITH TIES");
            } else {
                self.line(" LIMIT ",-8,8,0);
                if matches!(n.kind,Form::Null) { self.put("ALL"); } else { self.expr(n,false)?; }
            }
        }
        for l in &t.locks { self.line(l,-8,8,0); }
        Some(())
    }

    fn rows(&mut self, rows: &[Vec<Node>]) -> Option<()> {
        self.put("VALUES ");
        for (n,row) in rows.iter().enumerate() {
            self.put(if n > 0 { ", (" } else { "(" });
            for (n,e) in row.iter().enumerate() {
                if n > 0 { self.put(","); }
                self.top(e,false)?;
            }
            self.put(")");
        }
        Some(())
    }

    fn arm(&mut self, a: &Arm, names: Option<&[String]>, seen: bool) -> Option<()> {
        let (op,all,left,right) = match a {
            Arm::Leaf(t) => {
                let nested = !t.ctes.is_empty() || !t.order.is_empty() || !t.locks.is_empty() || t.offset.is_some() || t.limit.is_some() ||
                    matches!(t.body,Body::Set(_));
                if nested { self.put("("); }
                self.query(t,names,seen)?;
                if nested { self.put(")"); }
                return Some(());
            }
            Arm::Set { op,all,left,right } => (*op,*all,left,right),
        };
        let apart = matches!(&**left,Arm::Set { op: o,all: a,.. } if *o != op || *a != all);
        if apart { self.put("("); self.line("",8,0,0); }
        self.arm(left,names,seen)?;
        if apart { self.line(") ",-8,0,0); } else { self.line("",0,0,0); }
        self.put(op);
        self.put(if all { " ALL " } else { " " });
        let apart = matches!(&**right,Arm::Set { .. });
        if apart { self.put("("); }
        self.line("",if apart { 8 } else { 0 },0,0);
        self.arm(right,names,false)?;
        if apart {
            self.level = self.level.saturating_sub(STEP);
            self.line(")",0,0,0);
        }
        Some(())
    }

    fn basic(&mut self, b: &Basic, seen: bool) -> Option<()> {
        self.put("SELECT");
        if let Some(on) = &b.distinct {
            self.put(" DISTINCT");
            if !on.is_empty() {
                self.put(" ON (");
                for (n,k) in on.iter().enumerate() {
                    if n > 0 { self.put(", "); }
                    self.key(&k.node,true)?;
                }
                self.put(")");
            }
        }
        let names = self.names.clone();
        for (n,(e,name)) in b.targets.iter().zip(&names).enumerate() {
            self.put(if n > 0 { ", " } else { " " });
            self.item(n == 0,|p| {
                p.top(e,true)?;
                let own = match &e.kind {
                    Form::Var { name,.. } => name.as_deref(),
                    _ if seen => None,
                    _ => Some("?column?"),
                };
                if own != Some(name.as_str()) { p.put(&format!(" AS {}",quote(name))); }
                Some(())
            })?;
        }
        for (n,f) in b.from.iter().enumerate() {
            if n == 0 { self.line(" FROM ",-8,8,2); self.from(f)?; continue; }
            self.put(", ");
            self.item(false,|p| p.from(f))?;
        }
        if let Some(e) = &b.filter {
            self.line(" WHERE ",-8,8,1);
            self.expr(e,false)?;
        }
        if !b.group.is_empty() || !b.grouping.is_empty() {
            self.line(" GROUP BY ",-8,8,1);
            if b.group_distinct { self.put("DISTINCT "); }
            if b.grouping.is_empty() { self.keys(&b.group)?; } else { self.grouping(&b.grouping,&b.group,"")?; }
        }
        if let Some(e) = &b.having {
            self.line(" HAVING ",-8,8,0);
            self.expr(e,false)?;
        }
        for (n,(name,spec)) in b.windows.iter().enumerate() {
            if n == 0 { self.line(" WINDOW ",-8,8,1); } else { self.put(", "); }
            self.put(&quote(name));
            self.put(" AS ");
            self.spec(spec)?;
        }
        Some(())
    }

    /// The items inside `kind`, or those of GROUP BY itself.
    fn grouping(&mut self, items: &[sql::Grouping], group: &[Node], kind: &str) -> Option<()> {
        for (n,item) in items.iter().enumerate() {
            if n > 0 { self.put(", "); }
            match item {
                sql::Grouping::Keys(set) => {
                    let list = set.iter().map(|i| group.get(*i).cloned()).collect::<Option<Vec<_>>>()?;
                    let bare = !list.is_empty() && (kind.is_empty() || kind != "sets" && list.len() == 1);
                    if !bare { self.put("("); }
                    self.keys(&list)?;
                    if !bare { self.put(")"); }
                }
                sql::Grouping::Nested("sets",inner) if kind == "sets" => self.grouping(inner,group,kind)?,
                sql::Grouping::Nested(word,inner) => {
                    self.put(match *word { "sets" => "GROUPING SETS (", "cube" => "CUBE(", _ => "ROLLUP(" });
                    self.grouping(inner,group,word)?;
                    self.put(")");
                }
            }
        }
        Some(())
    }

    fn keys(&mut self, all: &[Node]) -> Option<()> {
        for (n,e) in all.iter().enumerate() {
            if n > 0 { self.put(", "); }
            self.key(e,false)?;
        }
        Some(())
    }

    /// A key of ORDER BY, GROUP BY or the like.
    fn key(&mut self, e: &Node, sorting: bool) -> Option<()> {
        match &e.kind {
            Form::Const(_) | Form::Null => return self.constant(e,1),
            Form::Var { .. } => {
                let old = std::mem::replace(&mut self.sorting,sorting);
                let done = self.expr(e,true);
                self.sorting = old;
                return done;
            }
            _ => {}
        }
        let around = self.pretty || matches!(e.kind,Form::Call(_) | Form::Shaped(..) | Form::Cast { how: How::Function,.. });
        if around { self.put("("); }
        self.expr(e,true)?;
        if around { self.put(")"); }
        Some(())
    }

    fn order(&mut self, all: &[Key]) -> Option<()> {
        for (n,k) in all.iter().enumerate() {
            if n > 0 { self.put(", "); }
            match k.column {
                Some(n) => self.put(&n.saturating_add(1).to_string()),
                None => self.key(&k.node,true)?,
            }
            if k.descending { self.put(" DESC"); }
            if k.nulls_first != k.descending { self.put(if k.nulls_first { " NULLS FIRST" } else { " NULLS LAST" }); }
        }
        Some(())
    }

    fn from(&mut self, f: &From) -> Option<()> {
        match f {
            From::Join { kind,left,right,using,on } => {
                self.open();
                self.from(left)?;
                let bare = using.is_empty() && on.is_none();
                self.line(match kind {
                    JoinKind::Inner if bare => " CROSS JOIN ",
                    JoinKind::Inner => " JOIN ",
                    JoinKind::Left => " LEFT JOIN ",
                    JoinKind::Right => " RIGHT JOIN ",
                    JoinKind::Full => " FULL JOIN ",
                },-8,8,4);
                let apart = self.pretty && matches!(&**right,From::Join { .. });
                if apart { self.put("("); }
                self.from(right)?;
                if apart { self.put(")"); }
                if !using.is_empty() {
                    let list: Vec<String> = using.iter().map(|c| quote(c)).collect();
                    self.put(&format!(" USING ({})",list.join(", ")));
                } else if let Some(e) = on {
                    self.put(" ON ");
                    self.open();
                    self.expr(e,false)?;
                    self.close();
                } else if !matches!(kind,JoinKind::Inner) { self.put(" ON TRUE"); }
                self.close();
            }
            From::Rel { source,lateral,alias,columns } => {
                if *lateral { self.put("LATERAL "); }
                match source {
                    Source::Name(name) | Source::Sample(name,_) => self.put(name),
                    Source::Query(t) => {
                        self.put("(");
                        self.query(t,None,true)?;
                        self.put(")");
                    }
                    Source::Calls { calls,lists,together,ordinality } => {
                        if *together { self.put("ROWS FROM("); }
                        for (n,c) in calls.iter().enumerate() {
                            if n > 0 { self.put(", "); }
                            let plain = matches!(c.kind,Form::Call(_) | Form::Shaped(..) | Form::Keyword(_) | Form::List(..) | Form::Xml(_));
                            if plain { self.expr(c,true)?; } else {
                                self.put("CAST(");
                                self.expr(c,true)?;
                                let ty = self.label(c.ty,c.typmod)?;
                                self.put(&format!(" AS {})",ty));
                            }
                            if let Some(list) = lists.get(n).filter(|l| !l.is_empty()) { self.put(" AS "); self.put(list); }
                        }
                        if *together { self.put(")"); }
                        if *ordinality { self.put(" WITH ORDINALITY"); }
                    }
                }
                if let Some(a) = alias { self.put(" "); self.put(&quote(a)); }
                self.put(columns);
                if let Source::Sample(_,s) = source {
                    self.put(&format!(" TABLESAMPLE {} (",s.method));
                    for (n,a) in s.args.iter().enumerate() {
                        if n > 0 { self.put(", "); }
                        self.expr(a,false)?;
                    }
                    self.put(")");
                    if let Some(e) = &s.seed { self.put(" REPEATABLE ("); self.expr(e,false)?; self.put(")"); }
                }
            }
        }
        Some(())
    }

    fn spec(&mut self, s: &Spec) -> Option<()> {
        self.put("(");
        if let Some(b) = &s.base { self.put(&quote(b)); self.put(" "); }
        if !s.partition.is_empty() {
            self.put("PARTITION BY ");
            self.keys(&s.partition)?;
            self.put(" ");
        }
        if !s.order.is_empty() {
            self.put("ORDER BY ");
            self.order(&s.order)?;
            self.put(" ");
        }
        if let Some(f) = &s.frame {
            self.put(&f.unit);
            self.put(" BETWEEN ");
            self.bound(&f.start)?;
            self.put("AND ");
            self.bound(&f.end)?;
            match f.exclude.as_str() {
                "" => {}
                "CURRENT" => self.put("EXCLUDE CURRENT ROW "),
                other => self.put(&format!("EXCLUDE {} ",other)),
            }
        }
        self.trim();
        self.put(")");
        Some(())
    }

    fn bound(&mut self, b: &Limit) -> Option<()> {
        let (value,word) = match b {
            Limit::Current => { self.put("CURRENT ROW "); return Some(()); }
            Limit::Before(v) => (v," PRECEDING "),
            Limit::After(v) => (v," FOLLOWING "),
        };
        match value { Some(e) => self.expr(e,false)?, None => self.put("UNBOUNDED") }
        self.put(word);
        Some(())
    }

    /// An item of a list where `t.*` would mean its columns.
    fn top(&mut self, e: &Node, implicit: bool) -> Option<()> {
        self.expr(e,implicit)?;
        if let Form::Var { name: None,label,.. } = &e.kind {
            let label = if label.is_empty() { self.label(e.ty,-1)? } else { label.clone() };
            self.put(&format!("::{}",label));
        }
        Some(())
    }

    fn list(&mut self, all: &[Node]) -> Option<()> {
        for (n,e) in all.iter().enumerate() {
            if n > 0 { self.put(", "); }
            self.expr(e,true)?;
        }
        Some(())
    }

    /// PostgreSQL's `isSimpleNode`.
    fn simple(&self, e: &Node, around: Around) -> bool {
        match &e.kind {
            Form::Cast { how: How::Function,.. } => true,
            Form::Cast { arg,.. } => self.simple(arg,Around::Other),
            Form::Op { symbol,args } => match around {
                Around::Op(outer,left,binary) => {
                    let (a,b) = (precedence(symbol),precedence(outer));
                    args.len() == 2 && binary && a != 0 && b != 0 && (a > b || a == b && left)
                }
                Around::Other => false,
                _ => true,
            },
            Form::Is(_,"DOCUMENT") => true,
            Form::Query { .. } | Form::IsNull(..) | Form::Is(..) | Form::Distinct(_) => !matches!(around,Around::Op(..) | Around::Other),
            Form::And(_) | Form::Not(_) => matches!(around,Around::And | Around::Or),
            Form::Or(_) => matches!(around,Around::Or),
            Form::Each { .. } | Form::Rows { .. } | Form::Collate(..) => false,
            _ => true,
        }
    }

    fn part(&mut self, e: &Node, implicit: bool, around: Around) -> Option<()> {
        let apart = self.pretty && !self.simple(e,around);
        if apart { self.put("("); }
        self.expr(e,implicit)?;
        if apart { self.put(")"); }
        Some(())
    }

    /// A date, time, interval or bytea literal as this session writes such a
    /// value: a stored one has the default styles. `None` for other types.
    fn styled(&self, ty: u32, s: &str) -> Option<String> {
        let ty = super::resolve::plain(ty)?;
        let of = ty.element().unwrap_or(ty);
        if !matches!(of,Type::Date | Type::Timestamp | Type::Timestamptz | Type::Interval | Type::Bytea) { return None; }
        let value = types::parse_text(ty,s).ok()?;
        self.db.settings.format(&value)
    }

    /// A literal: `label` below 0 leaves its type out, and above 0 has it
    /// always.
    fn constant(&mut self, e: &Node, label: i8) -> Option<()> {
        let needed = match &e.kind {
            Form::Null => { self.put("NULL"); true }
            Form::Const(s) => match e.ty {
                16 => { self.put(s); false }
                23 if !s.starts_with('-') => { self.put(s); false }
                1700 if s.starts_with(|c: char| c.is_ascii_digit()) && s.contains(['.','e','E']) => { self.put(s); e.typmod >= 0 }
                _ => {
                    let shown = self.styled(e.ty,s);
                    self.put(&literal(shown.as_deref().unwrap_or(s)));
                    e.ty != UNKNOWN
                }
            },
            _ => return None,
        };
        if label < 0 || !needed && label == 0 { return Some(()); }
        let ty = if e.ty == UNKNOWN { "unknown".to_string() } else { self.label(e.ty,e.typmod)? };
        self.put(&format!("::{}",ty));
        Some(())
    }

    /// `implicit` tells whether a cast that PostgreSQL added is shown.
    fn expr(&mut self, e: &Node, implicit: bool) -> Option<()> {
        match &e.kind {
            Form::Const(_) | Form::Null => self.constant(e,0)?,
            Form::Param => return None,
            Form::Var { table,name,.. } => {
                let clash = self.sorting && self.names.iter().zip(&self.targets).any(|(n,t)| Some(n) == name.as_ref() && t != e);
                if let (Some(t),true) = (table,self.prefix || name.is_none() || clash) { self.put(&quote(t)); self.put("."); }
                match name { Some(n) => self.put(&quote(n)), None => self.put("*") }
            }
            Form::Keyword(s) => self.put(s),
            Form::Op { symbol,args } => {
                self.open();
                if let [l,r] = args.as_slice() {
                    self.part(l,true,Around::Op(symbol,true,true))?;
                    self.put(&format!(" {} ",symbol));
                    self.part(r,true,Around::Op(symbol,false,true))?;
                } else {
                    self.put(&format!("{} ",symbol));
                    self.part(args.first()?,true,Around::Op(symbol,false,false))?;
                }
                self.close();
            }
            Form::Distinct(args) => {
                self.open();
                self.part(args.first()?,true,Around::Other)?;
                self.put(" IS DISTINCT FROM ");
                self.part(args.get(1)?,true,Around::Other)?;
                self.close();
            }
            Form::Each { symbol,all,args } => {
                let array = args.get(1)?;
                self.open();
                self.part(args.first()?,true,Around::Other)?;
                self.put(&format!(" {} {} (",symbol,if *all { "ALL" } else { "ANY" }));
                self.part(array,true,Around::Other)?;
                if matches!(array.kind,Form::Query { link: Link::Scalar,.. }) {
                    let ty = self.label(array.ty,array.typmod)?;
                    self.put(&format!("::{}",ty));
                }
                self.put(")");
                self.close();
            }
            Form::Rows { symbol,left,right } => {
                self.put("(ROW(");
                self.list(left)?;
                self.put(&format!(") {} ROW(",symbol));
                self.list(right)?;
                self.put("))");
            }
            Form::And(args) | Form::Or(args) => {
                let and = matches!(e.kind,Form::And(_));
                self.open();
                for (n,a) in args.iter().enumerate() {
                    if n > 0 { self.put(if and { " AND " } else { " OR " }); }
                    self.part(a,false,if and { Around::And } else { Around::Or })?;
                }
                self.close();
            }
            Form::Not(arg) => {
                self.open();
                self.put("NOT ");
                self.part(arg,false,Around::Not)?;
                self.close();
            }
            Form::IsNull(arg,not) => {
                self.open();
                self.part(arg,true,Around::Other)?;
                self.put(if *not { " IS NOT NULL" } else { " IS NULL" });
                self.close();
            }
            // The only one that PostgreSQL always writes this way.
            Form::Is(arg,"DOCUMENT") => {
                if self.pretty { self.put("("); }
                self.expr(arg,true)?;
                self.put(if self.pretty { ") IS DOCUMENT" } else { " IS DOCUMENT" });
            }
            Form::Is(arg,text) => {
                self.open();
                self.part(arg,false,Around::Other)?;
                self.put(&format!(" IS {}",text));
                self.close();
            }
            Form::Cast { explicit: false,arg,.. } if !implicit => self.part(arg,false,Around::Other)?,
            Form::Cast { arg,.. } => {
                if matches!(arg.kind,Form::Const(_) | Form::Null) && arg.ty == e.ty && arg.typmod == -1 { self.constant(arg,-1)?; }
                else {
                    self.open();
                    self.part(arg,false,Around::Other)?;
                    self.close();
                }
                let ty = self.label(e.ty,e.typmod)?;
                self.put(&format!("::{}",ty));
            }
            Form::Query { link,test,row,query } => {
                self.put(if *link == Link::Array { "ARRAY(" } else { "(" });
                if *row {
                    self.put("(");
                    self.list(test)?;
                    self.put(")");
                } else if let Some(t) = test.first() { self.expr(t,true)?; }
                let around = match link {
                    Link::Scalar | Link::Array => false,
                    Link::Exists => { self.put("EXISTS "); true }
                    Link::Any(op) if op == "=" => { self.put(" IN "); true }
                    Link::Any(op) => { self.put(&format!(" {} ANY ",op)); true }
                    Link::All(op) => { self.put(&format!(" {} ALL ",op)); true }
                };
                if around { self.put("("); }
                self.query(query,None,false)?;
                self.put(if around { "))" } else { ")" });
            }
            Form::Case { arg,whens,other } => {
                self.line("CASE",0,4,0);
                if let Some(a) = arg { self.put(" "); self.expr(a,true)?; }
                for (test,result) in whens {
                    self.line("WHEN ",0,0,0);
                    self.expr(test,false)?;
                    self.put(" THEN ");
                    self.expr(result,true)?;
                }
                self.line("ELSE ",0,0,0);
                self.expr(other,true)?;
                self.line("END",-4,0,0);
            }
            Form::List(word,args) => {
                self.put(word);
                self.put("(");
                self.list(args)?;
                self.put(")");
            }
            Form::Array(items) => {
                self.put("ARRAY[");
                self.list(items)?;
                self.put("]");
                if items.is_empty() {
                    let ty = self.label(e.ty,-1)?;
                    self.put(&format!("::{}",ty));
                }
            }
            Form::Row(items) => {
                self.put("ROW(");
                for (n,e) in items.iter().enumerate() {
                    if n > 0 { self.put(", "); }
                    self.top(e,true)?;
                }
                self.put(")");
            }
            Form::Get { base,axes } => {
                let plain = matches!(base.kind,Form::Var { .. } | Form::Field(..));
                if !plain { self.put("("); }
                self.expr(base,true)?;
                if !plain { self.put(")"); }
                for (low,high) in axes {
                    self.put("[");
                    if let Some(e) = low { self.expr(e,false)?; }
                    if let Some(high) = high {
                        self.put(":");
                        if let Some(e) = high { self.expr(e,false)?; }
                    }
                    self.put("]");
                }
            }
            Form::Field(arg,name) => {
                let plain = matches!(arg.kind,Form::Get { .. } | Form::Field(..));
                if !plain { self.put("("); }
                self.expr(arg,true)?;
                if !plain { self.put(")"); }
                self.put(&format!(".{}",quote(name)));
            }
            Form::Shaped(shape,args) => self.shaped(*shape,args)?,
            Form::Xml(pieces) => {
                for (words,arg) in pieces {
                    self.put(words);
                    if let Some(arg) = arg { self.expr(arg,true)?; }
                }
            }
            Form::Collate(arg,name) => {
                self.open();
                self.part(arg,implicit,Around::Other)?;
                self.put(&format!(" COLLATE {}",name));
                self.close();
            }
            Form::Call(c) => self.call(c)?,
        }
        Some(())
    }

    fn shaped(&mut self, shape: Shape, args: &[Node]) -> Option<()> {
        let (a,b) = (args.first()?,args.get(1));
        match shape {
            Shape::CollationFor => {
                self.put("COLLATION FOR (");
                self.expr(a,false)?;
                self.put(")");
            }
            Shape::Zone => {
                self.put("(");
                self.part(b?,false,Around::Other)?;
                self.put(" AT TIME ZONE ");
                self.part(a,false,Around::Other)?;
                self.put(")");
            }
            Shape::Extract => {
                let Form::Const(field) = &a.kind else { return None; };
                self.put(&format!("EXTRACT({} FROM ",field));
                self.expr(b?,false)?;
                self.put(")");
            }
            Shape::Position => {
                self.put("POSITION((");
                self.expr(b?,false)?;
                self.put(") IN (");
                self.expr(a,false)?;
                self.put("))");
            }
            Shape::Trim(side) => {
                self.put(&format!("TRIM({} ",side));
                if let Some(b) = b { self.expr(b,false)?; self.put(" "); }
                self.put("FROM ");
                self.expr(a,false)?;
                self.put(")");
            }
            Shape::Substring | Shape::Similar | Shape::Overlay => {
                let (name,words) = match shape {
                    Shape::Substring => ("SUBSTRING(",[" FROM "," FOR ",""]),
                    Shape::Similar => ("SUBSTRING(",[" SIMILAR "," ESCAPE ",""]),
                    _ => ("OVERLAY(",[" PLACING "," FROM "," FOR "]),
                };
                self.put(name);
                self.expr(a,false)?;
                for (e,word) in args.iter().skip(1).zip(words) { self.put(word); self.expr(e,false)?; }
                self.put(")");
            }
        }
        Some(())
    }

    fn call(&mut self, c: &Call) -> Option<()> {
        self.put(&c.name);
        self.put("(");
        if c.distinct { self.put("DISTINCT "); }
        if c.star { self.put("*"); }
        for (n,e) in c.args.iter().enumerate() {
            if n > 0 { self.put(", "); }
            if c.variadic && n.saturating_add(1) == c.args.len() { self.put("VARIADIC "); }
            if let Some(Some(name)) = c.names.get(n) { self.put(&format!("{} => ",quote(name))); }
            self.expr(e,true)?;
        }
        if c.within { self.put(") WITHIN GROUP (ORDER BY "); } else if !c.order.is_empty() { self.put(" ORDER BY "); }
        self.order(&c.order)?;
        self.put(")");
        if let Some(e) = &c.filter {
            self.put(" FILTER (WHERE ");
            self.expr(e,false)?;
            self.put(")");
        }
        match &c.over {
            Some(Over::Name(n)) => { self.put(" OVER "); self.put(&quote(n)); }
            Some(Over::Spec(s)) => { self.put(" OVER "); self.spec(s)?; }
            None => {}
        }
        Some(())
    }
}
