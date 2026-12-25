//! Which stored definitions use which user operators, for DROP. A stored
//! expression of a table pins the operator with its function. Views, policies,
//! rules, domains and trigger conditions keep SQL text, so they're bound again
//! to see what their names mean.
use super::*;

impl Engine {
    /// Whether dropping what `wanted` accepts can take operators with it, so
    /// that stored SQL has to be bound to tell.
    pub(super) fn operators_wanted(&self, wanted: &dyn Fn(u32) -> bool) -> bool {
        self.objects.operators.iter().any(|(&id,o)| wanted(id) || o.function >= 16384 && wanted(o.function))
    }

    /// Whether a definition that was bound to `facts` uses what `wanted`
    /// accepts. `calls` are the functions that it's bound to. A function that
    /// it reaches only through an operator is the operator's business.
    pub(super) fn bound_uses(&self, calls: &[u32], facts: Option<&literals::Literals>, wanted: &dyn Fn(u32) -> bool) -> bool {
        let Some(facts) = facts else { return calls.iter().any(|&id| wanted(id)); };
        facts.operators().iter().any(|&id| wanted(id)) || calls.iter().any(|&call| wanted(call) && (facts.direct().contains(&call)
            || !facts.operators().iter().any(|id| self.objects.operators.get(id).map_or(false,|o| o.function == call))))
    }

    /// What binding a definition notes, or nothing if it doesn't bind now.
    fn facts<T>(&self, bind: impl FnOnce() -> Result<T,SqlError>) -> Option<literals::Literals> {
        let defining = self.defining_view.replace(true);
        let result = self.noting(true,bind);
        self.defining_view.set(defining);
        result.ok().map(|(_,facts)| facts)
    }

    /// Whether a policy clause that has to be bound uses what `wanted` accepts.
    pub(super) fn clause_uses(&self, t: &Table, c: &policies::Clause, wanted: &dyn Fn(u32) -> bool) -> bool {
        if c.is_empty() { return false; }
        let facts = self.facts(|| self.bind_clause(t,c));
        self.bound_uses(&c.calls,facts.as_ref(),wanted)
    }

    pub(super) fn domain_uses(&self, d: &named::Domain, wanted: &dyn Fn(u32) -> bool) -> bool {
        let hit = |e: &sql::Expr, facts: Option<literals::Literals>| {
            literals::uses(e).into_iter().any(|(_,op)| op != 0 && wanted(op))
                || facts.map_or(false,|f| f.operators().iter().any(|&id| wanted(id)))
        };
        d.default.as_ref().map_or(false,|e| hit(e,self.facts(|| d.bind_default(e,Some(self)))))
            || d.checks.values().any(|e| hit(e,self.facts(|| named::bind_check(d,e,Some(self)))))
    }

    pub(super) fn rule_uses(&self, rule: &rules::Rule, wanted: &dyn Fn(u32) -> bool) -> bool {
        let facts = self.facts(|| {
            let def = self.current_rule(rule)?;
            self.under_path(&Some(rule.path.clone()),|| self.check_rule(&def,rule.rel))
        });
        facts.map_or(false,|f| f.operators().iter().chain(f.direct()).any(|&id| wanted(id)))
    }

    /// Whether a rule casts to a user type, which its source names by pin.
    pub(super) fn rule_casts(&self, rule: &rules::Rule, wanted: &dyn Fn(u32) -> bool) -> bool {
        if !rule.source.contains(sql::lexer::TYPE_PIN) { return false; }
        let mut casts = false;
        if let Ok(mut def) = rules::definition(&rule.source) {
            let read = rules::expressions(&mut def,&mut |e| if let sql::ExprKind::Cast { type_name,.. } = &e.kind {
                casts |= stored_types::pin_of(&type_name.name).map_or(false,|pin| wanted(pin.oid));
            });
            if read.is_err() { return false; }
        }
        casts
    }

    pub(super) fn condition_uses(&self, t: &plpgsql::Trigger, table: &Table, wanted: &dyn Fn(u32) -> bool) -> bool {
        if t.condition.is_empty() || t.bindings.is_empty() { return false; }
        let facts = self.facts(|| self.bind_when(table,t,Some(&t.bindings)));
        facts.map_or(false,|f| f.operators().iter().any(|&id| wanted(id)))
    }
}
