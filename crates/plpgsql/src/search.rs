//! `CREATE`, `DROP` and `ALTER TEXT SEARCH CONFIGURATION`. A name keeps its schema before a
//! NUL, as relation names do.
use super::*;
use parser::Cursor;

pub enum SearchCommand {
    /// The name and the `(parser = ..)` or `(copy = ..)` options.
    Create(String, Vec<(String, String)>),
    /// Whether `IF EXISTS` was written, the name and whether `CASCADE` was.
    Drop(bool, String, bool),
    Alter(String, SearchChange),
}

pub enum SearchChange {
    /// `ADD MAPPING` (`true`) or `ALTER MAPPING` of token types to dictionaries.
    Map(bool, Vec<String>, Vec<String>),
    /// `ALTER MAPPING [FOR ..] REPLACE old WITH new`; no token type means all.
    Replace(Vec<String>, String, String),
    /// Whether `IF EXISTS` was written, and the token types.
    Unmap(bool, Vec<String>),
    Rename(String),
    Owner(String),
    Schema(String),
}

impl Cursor<'_> {
    fn search_names(&mut self) -> Result<Vec<String>> {
        let mut names = vec![self.object()?];
        while self.eat(",") { names.push(self.object()?); }
        Ok(names)
    }

    /// The rest of a command, after `verb TEXT SEARCH CONFIGURATION`.
    pub(super) fn search_command(&mut self, verb: &str) -> Result<SearchCommand> {
        match verb {
            "create" => {
                let name = self.object()?;
                self.need("(")?;
                let mut options = Vec::new();
                loop {
                    let key = self.id()?;
                    self.need("=")?;
                    let value = match self.string() {
                        Ok(s) => s,
                        // Any other token, whose key is then refused.
                        Err(_) => match self.object() {
                            Ok(name) => name,
                            Err(_) => { let word = self.word(0).to_string(); self.bump(); word }
                        },
                    };
                    options.push((key, value));
                    if !self.eat(",") { break; }
                }
                self.need(")")?;
                Ok(SearchCommand::Create(name, options))
            }
            "drop" => {
                let missing = self.eat("if");
                if missing { self.need("exists")?; }
                let name = self.object()?;
                let cascade = self.eat("cascade");
                if !cascade { self.eat("restrict"); }
                Ok(SearchCommand::Drop(missing, name, cascade))
            }
            _ => {
                let name = self.object()?;
                let change = if self.eat("add") {
                    self.need("mapping")?;
                    self.need("for")?;
                    let tokens = self.search_names()?;
                    self.need("with")?;
                    SearchChange::Map(true, tokens, self.search_names()?)
                } else if self.eat("alter") {
                    self.need("mapping")?;
                    let tokens = if self.eat("for") { self.search_names()? } else { Vec::new() };
                    if self.eat("replace") {
                        let old = self.object()?;
                        self.need("with")?;
                        SearchChange::Replace(tokens, old, self.object()?)
                    } else {
                        if tokens.is_empty() { return Err(self.bad()); }
                        self.need("with")?;
                        SearchChange::Map(false, tokens, self.search_names()?)
                    }
                } else if self.eat("drop") {
                    self.need("mapping")?;
                    let missing = self.eat("if");
                    if missing { self.need("exists")?; }
                    self.need("for")?;
                    SearchChange::Unmap(missing, self.search_names()?)
                } else if self.eat("rename") {
                    self.need("to")?;
                    SearchChange::Rename(self.id()?)
                } else if self.eat("owner") {
                    self.need("to")?;
                    SearchChange::Owner(self.id()?)
                } else {
                    self.need("set")?;
                    self.need("schema")?;
                    SearchChange::Schema(self.id()?)
                };
                Ok(SearchCommand::Alter(name, change))
            }
        }
    }
}
