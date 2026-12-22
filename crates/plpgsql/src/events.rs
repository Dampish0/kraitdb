//! The statements on event triggers, which the engine gets as PL/pgSQL
//! utilities because their source names a function.
use super::*;
use parser::Cursor;

/// `CREATE EVENT TRIGGER`.
pub struct EventTriggerDef {
    pub name: String,
    pub event: String,
    /// Each `variable IN ('value', ..)` of the WHEN clause.
    pub filters: Vec<(String, Vec<String>)>,
    pub function: String,
}

pub enum EventTriggerChange {
    /// `O` (ENABLE), `D`, `R` (ENABLE REPLICA) or `A` (ENABLE ALWAYS).
    Enable(char),
    Owner(String),
    Rename(String),
}

impl Cursor<'_> {
    /// What follows `CREATE EVENT TRIGGER`.
    pub(super) fn create_event_trigger(&mut self) -> Result<EventTriggerDef> {
        let name = self.id()?;
        self.need("on")?;
        let event = self.id()?;
        let mut filters = Vec::new();
        if self.eat("when") {
            loop {
                let variable = self.id()?;
                self.need("in")?;
                self.need("(")?;
                let mut values = vec![self.string()?];
                while self.eat(",") { values.push(self.string()?); }
                self.need(")")?;
                filters.push((variable, values));
                if !self.eat("and") { break; }
            }
        }
        self.need("execute")?;
        if !self.eat("procedure") { self.need("function")?; }
        let function = self.object()?;
        self.need("(")?;
        self.need(")")?;
        Ok(EventTriggerDef { name, event, filters, function })
    }

    /// What follows `ALTER EVENT TRIGGER name`.
    pub(super) fn alter_event_trigger(&mut self) -> Result<EventTriggerChange> {
        if self.eat("disable") { return Ok(EventTriggerChange::Enable('D')); }
        if self.eat("enable") {
            let state = if self.eat("replica") { 'R' } else if self.eat("always") { 'A' } else { 'O' };
            return Ok(EventTriggerChange::Enable(state));
        }
        if self.eat("owner") {
            self.need("to")?;
            return Ok(EventTriggerChange::Owner(self.id()?));
        }
        self.need("rename")?;
        self.need("to")?;
        Ok(EventTriggerChange::Rename(self.id()?))
    }
}
