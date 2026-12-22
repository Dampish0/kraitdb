//! `CREATE`, `DROP` and `ALTER COLLATION`. A name keeps its schema before a
//! NUL, as relation names do.
use super::*;
use parser::Cursor;

pub enum CollationCommand {
    /// `CREATE COLLATION name (option = value, ...)` or `FROM existing`;
    /// `missing` is `IF NOT EXISTS`.
    Create { name: String, missing: bool, from: Option<String>, options: Vec<(String, String)> },
    /// Whether `IF EXISTS` was written, the names and whether `CASCADE` was.
    Drop(bool, Vec<String>, bool),
    Alter(String, CollationChange),
}

pub enum CollationChange { Rename(String), Owner(String), Schema(String), Refresh }

impl Cursor<'_> {
    /// The rest of a command, after `verb COLLATION`.
    pub(super) fn collation_command(&mut self, verb: &str) -> Result<CollationCommand> {
        match verb {
            "create" => {
                let missing = self.eat("if");
                if missing { self.need("not")?; self.need("exists")?; }
                let name = self.object()?;
                if self.eat("from") {
                    let from = Some(self.object()?);
                    return Ok(CollationCommand::Create { name, missing, from, options: Vec::new() });
                }
                self.need("(")?;
                let mut options = Vec::new();
                loop {
                    let key = self.id()?;
                    self.need("=")?;
                    let value = match self.string() {
                        Ok(s) => s,
                        Err(_) => self.id()?,
                    };
                    options.push((key, value));
                    if !self.eat(",") { break; }
                }
                self.need(")")?;
                Ok(CollationCommand::Create { name, missing, from: None, options })
            }
            "drop" => {
                let missing = self.eat("if");
                if missing { self.need("exists")?; }
                let mut names = vec![self.object()?];
                while self.eat(",") { names.push(self.object()?); }
                let cascade = self.eat("cascade");
                if !cascade { self.eat("restrict"); }
                Ok(CollationCommand::Drop(missing, names, cascade))
            }
            _ => {
                let name = self.object()?;
                let change = if self.eat("rename") { self.need("to")?; CollationChange::Rename(self.id()?) }
                    else if self.eat("owner") { self.need("to")?; CollationChange::Owner(self.id()?) }
                    else if self.eat("refresh") { self.need("version")?; CollationChange::Refresh }
                    else { self.need("set")?; self.need("schema")?; CollationChange::Schema(self.id()?) };
                Ok(CollationCommand::Alter(name, change))
            }
        }
    }
}
