//! What CREATE and ALTER do with a routine's options: checking their values,
//! working out the settings each call starts with, and writing them back as
//! the clauses that the stored statement holds.
use super::*;
use plpgsql::{Options, Routine, Setting};
use system::deparse::quote;

/// Settings whose value is a list of names.
pub(super) fn listed(name: &str) -> bool {
    matches!(name, "search_path" | "temp_tablespaces" | "local_preload_libraries" | "session_preload_libraries")
}

/// A parameter's own spelling, as SHOW and the catalogs print it.
fn canonical(name: &str) -> String {
    syscat::settings::find(name).map_or_else(|| name.to_ascii_lowercase(), |s| s.name.to_string())
}

/// Apply the clauses in order to the settings a routine already has. A
/// setting keeps its place when it's given another value.
pub(super) fn merge(config: &mut Vec<(String, String)>, options: &Options) -> Result<(), SqlError> {
    for c in &options.config {
        let name = canonical(&c.name);
        match &c.value {
            Setting::Set(v) => match config.iter_mut().find(|x| x.0 == name) {
                Some(x) => x.1 = v.clone(),
                None => config.push((name, v.clone())),
            },
            Setting::Default => if c.name == "all" { config.clear() } else { config.retain(|x| x.0 != name) },
            Setting::Current => return Err(SqlError::new("XX001", "invalid routine setting".to_string())),
        }
    }
    Ok(())
}

fn literal(s: &str) -> String { format!("'{}'", s.replace('\'', "''")) }

/// `SET name = value` for a stored statement.
pub(super) fn clause(name: &str, value: &str) -> String {
    let name = name.split('.').map(quote).collect::<Vec<_>>().join(".");
    let value = if listed(&name) && !value.is_empty() { value.to_string() } else { literal(value) };
    format!("SET {} = {}", name, value)
}

/// The option clauses that give a routine its attributes.
pub(super) fn clauses(f: &Routine) -> String {
    let mut out = Vec::new();
    if f.volatility != "volatile" { out.push(f.volatility.to_ascii_uppercase()); }
    if f.strict { out.push("STRICT".to_string()); }
    if f.definer { out.push("SECURITY DEFINER".to_string()); }
    if f.leakproof { out.push("LEAKPROOF".to_string()); }
    if f.parallel != "unsafe" { out.push(format!("PARALLEL {}", f.parallel.to_ascii_uppercase())); }
    if let Some(n) = &f.cost { out.push(format!("COST {}", n)); }
    if let Some(n) = &f.rows { out.push(format!("ROWS {}", n)); }
    out.extend(f.config.iter().map(|(n, v)| clause(n, v)));
    out.join(" ")
}

/// The `SET name TO ...` lines of pg_get_functiondef.
pub(super) fn definition_lines(f: &Routine) -> String {
    let mut out = String::new();
    for (name, value) in &f.config {
        let value = if listed(name) {
            settings::value::names(value).filter(|n| !n.is_empty()).map_or_else(|| "''".to_string(),
                |names| names.iter().map(|n| literal(n)).collect::<Vec<_>>().join(", "))
        } else { literal(value) };
        out.push_str(&format!(" SET {} TO {}\n", quote(name), value));
    }
    out
}

fn positive(text: &str, what: &str) -> Result<(), SqlError> {
    if text.parse::<f32>().map_or(false, |n| n > 0.0) { return Ok(()); }
    Err(SqlError::new("22023", format!("{} must be positive", what)))
}

impl Engine {
    /// Refuse what PostgreSQL refuses of the options that a statement gives
    /// `f`.
    pub(super) fn check_options(&self, f: &Routine, o: &Options) -> Result<(), SqlError> {
        if let Some((v, _)) = &o.cost { positive(v, "COST")?; }
        if let Some((v, _)) = &o.rows {
            positive(v, "ROWS")?;
            if !f.set { return Err(SqlError::new("22023", "ROWS is not applicable when function does not return a set".to_string())); }
        }
        if let Some((v, _)) = &o.parallel {
            if !matches!(v.as_str(), "safe" | "restricted" | "unsafe") {
                return Err(SqlError::new("42601", "parameter \"parallel\" must be SAFE, RESTRICTED, or UNSAFE".to_string()));
            }
        }
        if o.leakproof.map_or(false, |x| x.0) && !self.settings.is_superuser {
            return Err(SqlError::new("42501", "only superuser can define a leakproof function".to_string()));
        }
        Ok(())
    }

    /// Check each `SET` clause against the parameter it names, and replace
    /// `FROM CURRENT` by the value of the session.
    pub(super) fn settle_config(&self, o: &mut Options) -> Result<(), SqlError> {
        // One trial for the whole list: a search_path names what the settings after it name.
        let mut trial = self.settings.frame();
        for c in &mut o.config {
            let name = canonical(&c.name);
            if c.value == Setting::Current {
                let now = self.settings.current(&name)?.ok_or_else(|| settings::unrecognized(&name))?;
                c.value = Setting::Set(now);
            }
            let Setting::Set(value) = &c.value else { continue; };
            match name.as_str() {
                "transaction_isolation" => return Err(SqlError::new("25001",
                    "SET TRANSACTION ISOLATION LEVEL must be called before any query".to_string())),
                "transaction_deferrable" => return Err(SqlError::new("25001",
                    "SET TRANSACTION [NOT] DEFERRABLE must be called before any query".to_string())),
                "transaction_read_only" => return Err(SqlError::new("0A000",
                    "parameter \"transaction_read_only\" cannot be set locally in functions".to_string())),
                _ => {}
            }
            // PostgreSQL first looks the name up as the session would.
            if name == "default_text_search_config" && types::search::config(value).is_err()
                && self.configuration_setting(&self.settings, value).is_none() {
                self.remark(SqlError::new("42704", format!("text search configuration \"{value}\" does not exist")));
            }
            self.assign(&mut trial, "set", &name, Some(value))?;
        }
        Ok(())
    }

    /// Give the running frame the settings of its routine.
    pub(super) fn enter_config(&mut self, config: &[(String, String)]) -> Result<(), SqlError> {
        for (name, value) in config {
            let mut next = self.settings.clone();
            self.assign(&mut next, "set", name, Some(value))?;
            self.settings = next;
        }
        // Only what the routine itself sets outlives it.
        self.settings.forget_touched();
        Ok(())
    }
}
