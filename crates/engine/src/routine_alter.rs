//! `ALTER FUNCTION | PROCEDURE | ROUTINE`, and the lookup that it shares with
//! DROP. A change rewrites the stored CREATE statement, so that the OID, its
//! grants and everything that depends on it stay.
use super::*;
use functions_user::qualified;
use plpgsql::{parse_utility, Alteration, Argument, Options, Routine, Utility};
use system::deparse::quote;

/// What `ALTER` or `DROP` found for one entry.
pub(super) enum Found {
    Routine(u32, String),
    /// Nothing, with the signature as written.
    Missing(Option<String>),
}

fn kind_name(procedure: Option<bool>) -> &'static str {
    match procedure { Some(true) => "procedure", Some(false) => "function", None => "routine" }
}

pub(super) fn not_found(procedure: Option<bool>, signature: Option<String>, name: &str) -> SqlError {
    // PostgreSQL's lookup errors call a routine a function.
    let what = if procedure == Some(true) { "procedure" } else { "function" };
    let mut e = SqlError::new("42883", match signature {
        Some(s) => format!("{} {} does not exist", what, s),
        None => format!("could not find a {} named \"{}\"", what, name),
    });
    e.hint = Some(String::new());
    e
}

impl Engine {
    /// An argument list picks among all routines of the name; a bare name
    /// only among those of the requested kind.
    pub(super) fn find_routine(&self, procedure: Option<bool>, raw: &str, args: Option<&[Argument]>) -> Result<Found, SqlError> {
        let candidates = self.candidates(raw)?;
        let name = namespace::display_name(&qualified(raw));
        let wanted = |f: &Routine| procedure.map_or(true, |p| p == f.procedure);
        let mut found = self.objects.functions.iter().filter(|(id, f)| candidates.contains(id) && match args {
            Some(a) => functions_user::inputs(a) == functions_user::inputs(&f.args),
            None => wanted(f),
        });
        let signature = args.map(|a| format!("{}({})", name, self.argument_labels(a).join(", ")));
        let Some((&id, f)) = found.next() else { return Ok(Found::Missing(signature)); };
        let kind = kind_name(procedure);
        if found.next().is_some() {
            let mut e = SqlError::new("42725", format!("{} name \"{}\" is not unique", kind, name));
            e.hint = Some(format!("Specify the argument list to select the {} unambiguously.", kind));
            return Err(e);
        }
        if !wanted(f) {
            return Err(SqlError::new("42809", format!("{} is not a {}", signature.unwrap_or_default(), kind)));
        }
        Ok(Found::Routine(id, name))
    }

    pub(super) fn alter_routine(&mut self, procedure: Option<bool>, raw: &str, mut args: Option<Vec<Argument>>,
                                action: Alteration) -> Result<QueryResult, SqlError> {
        if let Some(a) = &mut args {
            self.resolve_arguments(a, false).map_err(|mut e| {
                if e.code == "42704" { e.message = signature::quoted_type(&e.message); }
                e
            })?;
        }
        let (id, name) = match self.find_routine(procedure, raw, args.as_deref())? {
            Found::Routine(id, name) => (id, name),
            Found::Missing(s) => return Err(not_found(procedure, s, &namespace::display_name(&qualified(raw)))),
        };
        let f = self.objects.functions.get(&id).cloned().ok_or_else(functions_user::invalid)?;
        let kind = if f.procedure { "procedure" } else { "function" };
        let tag = QueryResult::command(format!("ALTER {}", kind_name(procedure).to_ascii_uppercase()));
        if self.objects.aggregates.contains_key(&id) {
            if matches!(action, Alteration::Options(_)) {
                return Err(SqlError::new("42809", format!("\"{}\" is an aggregate function", name)));
            }
            self.own_aggregate(id, &name)?;
        } else { self.require_owner(id, kind, &name)?; }
        match action {
            Alteration::Owner(owner) => self.change_owner(id, kind, &f.name, &owner, f.schema)?,
            Alteration::Rename(new) => {
                self.require(f.schema, "schema", self.space_name(f.schema), "create")?;
                self.free_signature(&f, f.schema, &new)?;
                let mut g = (*f).clone();
                g.name = new;
                self.rewrite_routine(id, g, true)?;
            }
            Alteration::Schema(schema) => {
                let target = self.required_schema(&schema)?;
                if target == f.schema { return Ok(tag); }
                namespace::allow(target)?;
                if target == temporary::TEMP {
                    return Err(SqlError::new("0A000", "temporary routines are not supported".to_string()));
                }
                self.require(target, "schema", &schema, "create")?;
                self.free_signature(&f, target, &f.name)?;
                let mut g = (*f).clone();
                g.schema = target;
                self.rewrite_routine(id, g, true)?;
            }
            Alteration::Options(o) => self.alter_options(id, &f, o)?,
        }
        Ok(tag)
    }

    /// No other routine of that schema may have the name and input types.
    fn free_signature(&self, f: &Routine, schema: u32, name: &str) -> Result<(), SqlError> {
        let types = functions_user::inputs(&f.args);
        if !self.objects.functions.values().any(|o| o.schema == schema && o.name == name &&
            functions_user::inputs(&o.args) == types) { return Ok(()); }
        Err(SqlError::new("42723", format!("function {}({}) already exists in schema \"{}\"",
            name, self.argument_labels(&f.args).join(", "), self.space_name(schema))))
    }

    fn alter_options(&mut self, id: u32, f: &Routine, mut o: Options) -> Result<(), SqlError> {
        if f.procedure {
            if let Some(at) = o.function_only() {
                return Err(SqlError::at("42P13", "invalid attribute in procedure definition".to_string(), at));
            }
        }
        self.check_options(f, &o)?;
        self.settle_config(&mut o)?;
        let mut g = f.clone();
        g.apply(&o);
        routine_options::merge(&mut g.config, &o)?;
        self.rewrite_routine(id, g, false)
    }

    /// Store `g` in place of the routine `id`: the old statement with its
    /// option clauses, and its name if that changed, written anew.
    fn rewrite_routine(&mut self, id: u32, mut g: Routine, moved: bool) -> Result<(), SqlError> {
        if self.objects.aggregates.contains_key(&id) { return self.move_aggregate(id, g); }
        let Ok(Utility::Create(old)) = parse_utility(&g.source) else { return Err(functions_user::invalid()); };
        let mut edits: BTreeMap<usize, (usize, String)> = old.options.spans.iter()
            .map(|&(start, end)| (start, (end, String::new()))).collect();
        let (end, text) = edits.remove(&old.options_at).unwrap_or((old.options_at, String::new()));
        edits.insert(old.options_at, (end, format!(" {} {}", routine_options::clauses(&g), text)));
        if moved {
            edits.insert(old.name_span.0, (old.name_span.1,
                format!("{}.{}", quote(self.space_name(g.schema)), quote(&g.name))));
        }
        // An entry of the oldest layout names its result type.
        let declared = old.args.iter().map(|a| &a.declared).chain(&old.results);
        let types = g.args.iter().map(|a| (a.ty, a.declared.domain))
            .chain(g.outputs.iter().zip(&g.results).map(|(o, d)| (o.1, d.domain)));
        for (d, (ty, domain)) in declared.zip(types) {
            if d.name.is_empty() { continue; }
            if let Some(pin) = self.type_pin(ty, domain) {
                let suffix = if d.array { "[]" } else { "" };
                edits.insert(d.span.0, (d.span.1, format!("{}{}", pin.write(), suffix)));
            }
        }
        g.source = signature::splice(&g.source, edits)?;
        let Ok(Utility::Create(new)) = parse_utility(&g.source) else { return Err(functions_user::invalid()); };
        g.options = new.options;
        g.options_at = new.options_at;
        g.name_span = new.name_span;
        self.store_routine(Some(id), g)?;
        Ok(())
    }
}
