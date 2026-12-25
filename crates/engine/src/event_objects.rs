//! What event triggers know of a statement and of the database: its command
//! tag, whether it rewrites a table, and an inventory of the objects with the
//! names PostgreSQL gives them. `event_changes` compares two of them.
use super::*;
use functions_user::qualified;
use plpgsql::{parse_utility, Argument, ObjectCommand, Target, Utility};
use sql::lexer::TokenKind;
use system::quote;

/// The catalog, the OID in it, and the column or other part.
pub(super) type Key = (u32, u32, String);

pub(super) const RELATION: u32 = 1259;
pub(super) const TYPE: u32 = 1247;
pub(super) const ROUTINE: u32 = 1255;
const DEFAULT: u32 = 2604;
pub(super) const CONSTRAINT: u32 = 2606;
pub(super) const OPERATOR: u32 = 2617;
pub(super) const CAST: u32 = 2605;
const RULE: u32 = 2618;
pub(super) const TRIGGER: u32 = 2620;
pub(super) const NAMESPACE: u32 = 2615;
pub(super) const EXTENSION: u32 = 3079;
pub(super) const POLICY: u32 = 3256;

#[derive(Clone)]
pub(super) struct Object {
    pub kind: &'static str,
    pub sub: u32,
    pub schema: Option<String>,
    pub name: Option<String>,
    pub identity: String,
    pub names: Vec<String>,
    pub args: Vec<String>,
    /// The relation that it's a part of, or itself; 0 for none.
    pub relation: u32,
    /// Its place among the parts of one relation.
    pub rank: u8,
}

pub(super) type Inventory = BTreeMap<Key, Object>;

/// A row of `pg_event_trigger_ddl_commands()`.
pub(crate) struct Command {
    pub object: Option<(u32, u32, u32)>,
    pub tag: String,
    pub kind: String,
    pub schema: Option<String>,
    pub identity: Option<String>,
}

/// A row of `pg_event_trigger_dropped_objects()`.
pub(crate) struct Dropped {
    pub class: u32,
    pub oid: u32,
    pub original: bool,
    pub normal: bool,
    pub object: Object,
}

/// The words of a statement, as far as they tell its command.
pub(super) fn words(src: &str) -> Vec<String> {
    let Ok(tokens) = sql::lexer::tokenize(src) else { return Vec::new(); };
    tokens.into_iter().map(|t| match t.kind {
        TokenKind::Word { text, quoted: false } => text,
        TokenKind::Word { .. } => "\"".to_string(),
        _ => String::new(),
    }).collect()
}

/// The command tag of a statement that PL/pgSQL's parser takes.
fn utility_tag(src: &str) -> Option<String> {
    let words = words(src);
    let word = |i: usize| words.get(i).map_or("", String::as_str);
    let kind = |i: usize| match word(i) {
        "function" => Some("FUNCTION"), "procedure" => Some("PROCEDURE"), "routine" => Some("ROUTINE"),
        "aggregate" => Some("AGGREGATE"), "operator" => Some("OPERATOR"), "cast" => Some("CAST"),
        "trigger" => Some("TRIGGER"), "policy" => Some("POLICY"), "statistics" => Some("STATISTICS"),
        "collation" => Some("COLLATION"), "access" => Some("ACCESS METHOD"),
        "table" => Some("TABLE"), _ => None,
    };
    let verb = word(0).to_ascii_uppercase();
    match word(0) {
        "comment" => (!matches!(word(2), "database" | "role" | "tablespace" | "event")).then_some(verb),
        // A grant of a role, or on what belongs to the cluster, isn't watched.
        "grant" | "revoke" => {
            let on = words.iter().position(|w| w == "on")?;
            (!matches!(word(on.saturating_add(1)), "database" | "tablespace" | "parameter")).then_some(verb)
        }
        "alter" if word(1) == "default" => Some("ALTER DEFAULT PRIVILEGES".to_string()),
        "drop" if word(1) == "owned" => Some("DROP OWNED".to_string()),
        "create" | "alter" | "drop" => {
            let mut at = 1;
            if word(at) == "or" { at = 3; }
            if word(at) == "constraint" { at = 2; }
            kind(at).map(|k| format!("{} {}", verb, k))
        }
        _ => None,
    }
}

impl Engine {
    /// The command tag that event triggers know a statement by, or `None` if
    /// they don't fire for it.
    pub(super) fn event_tag(&self, statement: &Statement) -> Option<String> {
        use Statement as S;
        let relation = |n: &QualifiedName, table: &str| {
            let schema = self.resolve_schema(n);
            if self.objects.sequences.contains_key(&namespace::key(schema, &n.name)) { "ALTER SEQUENCE".to_string() }
            else { table.to_string() }
        };
        let view = |materialized: bool, verb: &str| format!("{} {}", verb, if materialized { "MATERIALIZED VIEW" } else { "VIEW" });
        let tag = match statement {
            S::Routine(src) | S::Comment(src) => return utility_tag(src),
            S::Existing(inner) => return self.event_tag(inner),
            S::Statistics(s) => match **s {
                sql::StatisticsStmt::Create { .. } => "CREATE STATISTICS",
                sql::StatisticsStmt::Alter { .. } => "ALTER STATISTICS",
                sql::StatisticsStmt::Drop { .. } => "DROP STATISTICS",
            },
            S::ViewOwner(_, m, _) | S::AlterView(_, _, m) => return Some(view(*m, "ALTER")),
            S::View(v) => return Some(view(v.materialized, "CREATE")),
            S::DropView(_, m) => return Some(view(*m, "DROP")),
            S::Owner(_, true, _) | S::RenameSchema(..) => "ALTER SCHEMA",
            S::Owner(n, false, _) => return Some(relation(n, "ALTER TABLE")),
            S::Alter(_, sql::Alter::RenameIndex(_) | sql::Alter::AttachIndex(_)) => "ALTER INDEX",
            S::Alter(n, _) => return Some(relation(n, "ALTER TABLE")),
            S::Temporary(..) | S::CreateTable(_) => "CREATE TABLE",
            S::TableAs(t, ..) => if t.into { "SELECT INTO" } else { "CREATE TABLE AS" },
            S::CreateSchema(..) => "CREATE SCHEMA",
            S::DropSchema(..) => "DROP SCHEMA",
            S::TypeDdl(_, _, src) => {
                let words = words(src);
                let domain = words.iter().take(2).any(|w| w == "domain");
                let create = words.first().map_or(false, |w| w == "create");
                return Some(format!("{} {}", if create { "CREATE" } else { "ALTER" }, if domain { "DOMAIN" } else { "TYPE" }));
            }
            S::DropType(_, domain) => if *domain { "DROP DOMAIN" } else { "DROP TYPE" },
            S::Refresh(..) => "REFRESH MATERIALIZED VIEW",
            S::CreateIndex(_) => "CREATE INDEX",
            S::DropIndex(..) => "DROP INDEX",
            S::Reindex(_) => "REINDEX",
            S::DropTable(_) => "DROP TABLE",
            S::AlterSequence(..) => "ALTER SEQUENCE",
            S::Sequence { alter, .. } => if *alter { "ALTER SEQUENCE" } else { "CREATE SEQUENCE" },
            S::DropSequence(_) => "DROP SEQUENCE",
            S::Extension { create, alter, .. } => if *alter { "ALTER EXTENSION" } else if *create { "CREATE EXTENSION" } else { "DROP EXTENSION" },
            _ => return None,
        };
        Some(tag.to_string())
    }

    /// The table that a statement is about to rewrite, and why: 1 for its
    /// persistence, 2 for a new column's value, 4 for a column's type.
    pub(super) fn rewritten(&self, statement: &Statement) -> Result<Option<(u32, i32)>, SqlError> {
        let (name, action) = match statement {
            Statement::Alter(name, action) => (name, action),
            _ => return Ok(None),
        };
        let schema = self.resolve_schema(name);
        let Some(table) = self.tables.values().find(|t| t.schema == schema && t.name == name.name) else { return Ok(None); };
        if table.view.is_some() { return Ok(None); }
        let reason = self.rewrite_reason(table, action)?;
        Ok((reason != 0).then_some((table.oid, reason)))
    }

    fn rewrite_reason(&self, table: &Table, action: &sql::Alter) -> Result<i32, SqlError> {
        use sql::Alter as A;
        Ok(match action {
            A::Multiple(all) => {
                let mut reason = 0;
                for a in all { reason |= self.rewrite_reason(table, a)?; }
                reason
            }
            A::Only(inner) => self.rewrite_reason(table, inner)?,
            A::Persistence(unlogged) => i32::from(*unlogged != table.unlogged),
            A::Add(c) | A::AddMissing(c) => {
                let serial = c.type_name.name.ends_with("serial");
                let computed = serial || c.generated.is_some() || c.identity.is_some()
                    || c.default.as_ref().map_or(false, |e| self.volatile(e));
                if computed && table.column_index(&c.name.name).is_none() { 2 } else { 0 }
            }
            A::ColumnType(column, to, using, _) => {
                let Some(old) = table.column_index(&column.name).and_then(|i| table.columns.get(i)) else { return Ok(0); };
                let (ty, modifier, domain) = self.expression_type(to)?;
                // Values of these keep their bytes.
                let kept = using.is_none() && domain == old.domain && match (old.ty, ty) {
                    (a, b) if a == b => modifier.map_or(true, |new| old.max_length.map_or(false, |was| new >= was)),
                    (Type::Varchar, Type::Text) => true,
                    (Type::Text, Type::Varchar) => modifier.is_none(),
                    _ => false,
                };
                if kept { 0 } else { 4 }
            }
            _ => 0,
        })
    }

    /// Whether an expression may give another value for each row.
    fn volatile(&self, expr: &sql::Expr) -> bool {
        let mut pending = vec![expr.clone()];
        while let Some(mut e) = pending.pop() {
            if let ExprKind::Function { name, .. } = &e.kind {
                if matches!(name.as_str(), "random" | "random_normal" | "nextval" | "clock_timestamp" | "gen_random_uuid" | "timeofday")
                    || self.objects.functions.values().any(|f| f.name == *name && f.volatility == "volatile") { return true; }
            }
            let mut children = Vec::new();
            {
                let (mut found, mut queries) = (Vec::new(), Vec::new());
                views::children(&mut e, &mut found, &mut queries);
                for child in found { children.push(child.clone()); }
            }
            pending.extend(children);
        }
        false
    }

    /// A type as object identities spell it.
    fn identity_type(&self, ty: Type) -> String {
        if let Some(element) = ty.element() { return format!("{}[]", self.identity_type(element)); }
        if let Type::Named(oid) = ty {
            if let Some(t) = self.objects.types.get(&oid) {
                return format!("{}.{}", quote(self.space_name(t.schema)), quote(&t.name));
            }
            if let Some(t) = self.tables.values().find(|t| system::relations::row_type(t.oid) == oid) {
                return format!("{}.{}", quote(self.space_name(t.schema)), quote(&t.name));
            }
        }
        let name = ty.name();
        if matches!(name, "integer" | "smallint" | "bigint" | "real" | "double precision" | "boolean" | "bit" | "bit varying"
            | "character" | "character varying" | "numeric" | "time without time zone" | "time with time zone"
            | "timestamp without time zone" | "timestamp with time zone" | "interval") { name.to_string() }
        else { format!("pg_catalog.{}", name) }
    }

    fn identity_argument(&self, a: &Argument) -> String {
        if a.declared.poly != 0 { return plpgsql::polymorphic_name(a.declared.poly).to_string(); }
        if a.declared.domain == 0 { return self.identity_type(a.ty); }
        let name = self.identity_type(Type::Named(a.declared.domain));
        if a.declared.array { format!("{}[]", name) } else { name }
    }

    /// Every object that a statement can create or drop.
    pub(super) fn event_objects(&self) -> Result<Inventory, SqlError> {
        let mut all = Inventory::new();
        let plain = |kind, schema: Option<&str>, name: Option<&str>, identity: String, names: Vec<String>| Object {
            kind, sub: 0, schema: schema.map(str::to_string), name: name.map(str::to_string), identity, names,
            args: Vec::new(), relation: 0, rank: 50,
        };
        let space = |id: u32| if id == temporary::TEMP { "pg_temp".to_string() } else { self.space_name(id).to_string() };
        let dotted = |schema: &str, name: &str| format!("{}.{}", quote(schema), quote(name));
        for (&oid, s) in &self.spaces {
            if oid == 11 || oid == temporary::TEMP { continue; }
            all.insert((NAMESPACE, oid, String::new()),
                plain("schema", None, Some(&s.name), quote(&s.name), vec![s.name.clone()]));
        }
        // A named type, or a relation's row type, and its array type.
        let types = |all: &mut Inventory, oid: u32, schema: &str, name: &str, kind_relation: u32| {
            let identity = dotted(schema, name);
            for (part, shown, identity, rank) in [("", name.to_string(), identity.clone(), 2),
                ("[]", format!("_{}", name), format!("{}[]", identity), 3)] {
                let mut o = plain("type", Some(schema), Some(&shown), identity.clone(), vec![identity]);
                o.relation = kind_relation;
                o.rank = rank;
                all.insert((TYPE, oid, part.to_string()), o);
            }
        };
        for (&oid, t) in &self.objects.types {
            let schema = space(t.schema);
            types(&mut all, oid, &schema, &t.name, 0);
            let named::Data::Domain(d) = &t.kind else { continue; };
            let identity = dotted(&schema, &t.name);
            for check in d.checks.keys() {
                let mut o = plain("domain constraint", Some(&schema), None, format!("{} on {}", quote(check), identity),
                    vec![identity.clone()]);
                o.args = vec![check.clone()];
                o.rank = 1;
                all.insert((CONSTRAINT, oid, check.clone()), o);
            }
        }
        for t in self.tables.values() {
            self.check_cancel()?;
            let schema = space(t.schema);
            let identity = dotted(&schema, &t.name);
            let kind = match t.kind() { "view" => "view", "materialized view" => "materialized view", _ => "table" };
            let part = |kind, name: Option<&str>, identity: String, names: Vec<String>, rank| {
                let mut o = plain(kind, Some(&schema), name, identity, names);
                o.relation = t.oid;
                o.rank = rank;
                o
            };
            let path = |last: &str| vec![schema.clone(), t.name.clone(), last.to_string()];
            all.insert((RELATION, t.oid, String::new()),
                part(kind, Some(&t.name), identity.clone(), vec![schema.clone(), t.name.clone()], 0));
            types(&mut all, system::relations::row_type(t.oid), &schema, &t.name, t.oid);
            if t.view.is_some() {
                let mut rule = part("rule", None, format!("\"_RETURN\" on {}", identity), path("_RETURN"), 10);
                rule.schema = None;
                all.insert((RULE, t.oid, "_RETURN".to_string()), rule);
            }
            for (i, c) in t.columns.iter().enumerate() {
                let number = u32::try_from(i.saturating_add(1)).unwrap_or(0);
                let mut column = part("table column", None, format!("{}.{}", identity, quote(&c.name)), path(&c.name), 11);
                column.sub = number;
                all.insert((RELATION, t.oid, c.name.clone()), column);
                if c.default.is_some() || c.generated.is_some() {
                    all.insert((DEFAULT, t.oid, c.name.clone()),
                        part("default value", None, format!("for {}.{}", identity, quote(&c.name)), path(&c.name), 4));
                }
            }
            let constraint = |name: &str, rank| part("table constraint", None,
                format!("{} on {}", quote(name), identity), path(name), rank);
            for r in &t.rules {
                all.insert((CONSTRAINT, r.oid, String::new()), constraint(&r.name, 5));
            }
            for x in &t.indexes {
                if !matches!(x.owner, index::Owner::None) || x.extra.options.exclude {
                    all.insert((CONSTRAINT, x.oid, String::new()), constraint(&x.spec.name, 6));
                }
                all.insert((RELATION, x.oid, String::new()), part("index", Some(&x.spec.name),
                    dotted(&schema, &x.spec.name), vec![schema.clone(), x.spec.name.clone()], 7));
            }
        }
        for s in self.objects.sequences.values() {
            let schema = space(s.schema);
            let mut o = plain("sequence", Some(&schema), Some(&s.name), dotted(&schema, &s.name),
                vec![schema.clone(), s.name.clone()]);
            let owner = s.owner.as_ref().and_then(|(table, _)| self.tables.get(table));
            o.relation = owner.map_or(0, |t| t.oid);
            o.rank = 1;
            all.insert((RELATION, s.id, String::new()), o);
        }
        for (&oid, f) in &self.objects.functions {
            let schema = space(f.schema);
            let args: Vec<String> = f.args.iter().filter(|a| a.mode != "out").map(|a| self.identity_argument(a)).collect();
            let kind = if self.objects.aggregates.contains_key(&oid) { "aggregate" }
                else if f.procedure { "procedure" } else { "function" };
            let mut o = plain(kind, Some(&schema), None, format!("{}({})", dotted(&schema, &f.name), args.join(",")),
                vec![schema.clone(), f.name.clone()]);
            o.args = args;
            all.insert((ROUTINE, oid, String::new()), o);
        }
        for (&oid, o) in &self.objects.operators {
            let schema = space(o.schema);
            let side = |a: &Option<Argument>| a.as_ref().map_or_else(|| "NONE".to_string(), |a| self.identity_argument(a));
            let args = vec![side(&o.def.left), side(&o.def.right)];
            let mut object = plain("operator", Some(&schema), None,
                format!("{}.{}({})", quote(&schema), o.name, args.join(",")), vec![schema.clone(), o.name.clone()]);
            object.args = args;
            all.insert((OPERATOR, oid, String::new()), object);
        }
        for (&oid, c) in &self.objects.casts {
            let (from, to) = (self.identity_argument(&c.def.source), self.identity_argument(&c.def.target));
            let mut object = plain("cast", None, None, format!("({} AS {})", from, to), vec![from]);
            object.args = vec![to];
            all.insert((CAST, oid, String::new()), object);
        }
        for (&oid, (t, _)) in &self.objects.triggers {
            let Ok(table) = self.trigger_table(t.table_oid) else { continue; };
            let schema = space(table.schema);
            let mut o = plain("trigger", Some(&schema), None, format!("{} on {}", quote(&t.name), dotted(&schema, &table.name)),
                vec![schema.clone(), table.name.clone(), t.name.clone()]);
            o.relation = table.oid;
            o.rank = 8;
            all.insert((TRIGGER, oid, String::new()), o);
        }
        for (&oid, p) in &self.sec().policies {
            let Some(table) = self.tables.of(p.table) else { continue; };
            let schema = space(table.schema);
            let mut o = plain("policy", Some(&schema), None, format!("{} on {}", quote(&p.name), dotted(&schema, &table.name)),
                vec![schema.clone(), table.name.clone(), p.name.clone()]);
            o.relation = table.oid;
            o.rank = 9;
            all.insert((POLICY, oid, String::new()), o);
        }
        for (&oid, c) in &self.objects.collations {
            let schema = space(c.schema);
            all.insert((collations::CLASS, oid, String::new()), plain("collation", Some(&schema), Some(&c.name),
                dotted(&schema, &c.name), vec![schema.clone(), c.name.clone()]));
        }
        for s in self.objects.extended.values() {
            let schema = space(s.schema);
            let mut o = plain("statistics object", Some(&schema), Some(&s.name), dotted(&schema, &s.name),
                vec![schema.clone(), s.name.clone()]);
            o.relation = s.table;
            o.rank = 10;
            all.insert((statistics_objects::CLASS, s.oid, String::new()), o);
        }
        for (name, e) in self.objects.statistics.extensions.iter() {
            all.insert((EXTENSION, e.0, String::new()),
                plain("extension", None, Some(name), quote(name), vec![name.clone()]));
        }
        Ok(all)
    }
}
