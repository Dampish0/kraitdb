# Rules

`CREATE [OR REPLACE] RULE`, `DROP RULE [IF EXISTS]`, `ALTER RULE .. RENAME TO`,
`COMMENT ON RULE` and `ALTER TABLE .. ENABLE [REPLICA | ALWAYS] | DISABLE RULE`
work as in PostgreSQL 17.

```sql
CREATE RULE keep_history AS ON UPDATE TO account WHERE old.balance <> new.balance
  DO ALSO INSERT INTO history VALUES (old.id, old.balance);
```

A rule is for `INSERT`, `UPDATE` or `DELETE` on a table or view. It does its
actions `ALSO` or `INSTEAD`, can have a condition, and reads the rows of the
write as `NEW` and `OLD`. Actions are `SELECT`, `INSERT`, `UPDATE`, `DELETE`,
`NOTIFY`, a parenthesized list of these, or `NOTHING`. `ON SELECT` is only a
view's `_RETURN` rule, which `CREATE OR REPLACE RULE` can give a new query.

## What runs

The write is rewritten on the parsed statement. Each action is joined to a
derived table of what the write would do, so it runs once over all the rows.

- Rules fire in the order of their names.
- For `INSERT` the original runs before the actions, for `UPDATE` and `DELETE`
  after them. An unconditional `INSTEAD` rule stops the original. A
  conditional one leaves it the rows for which the condition isn't true.
- `RETURNING` needs an unconditional `INSTEAD` rule with a `RETURNING` list,
  whose entries stand for the relation's columns. The write's own `RETURNING`
  is evaluated over the rows that the action returns, joined to those of the
  write's `FROM` or `USING`. Entries it doesn't read aren't evaluated.
- The command tag is the original's. Without it, it counts the rows of the
  last `INSTEAD` action of the same kind.
- The actions run with the privileges of the relation's owner. The write needs
  the session's own privilege on the relation that it names.
- A rule that leads back to itself fails with `42P17`.
- `MERGE` and `ON CONFLICT` refuse a relation with rules, and writes in `WITH`
  accept only the rules that PostgreSQL accepts there.

`pg_rules`, `pg_rewrite`, `pg_get_ruledef()`, `pg_depend`,
`pg_class.relhasrules` and psql's `\d` show rules. `DROP TABLE` and
`DROP VIEW` take a relation's rules with it. Dropping what another relation's
rule reads needs `CASCADE`. pg_dump dumps and restores rules.

## Differences from PostgreSQL

- An action that is a `SELECT` runs, but its rows aren't sent to the client.
- A rule finds functions, operators and types by name, in the schemas that
  were on its creator's `search_path`, and not by identity. So it doesn't keep
  them (or a sequence) from being dropped or renamed, after which writes fail,
  and an overload that is added to those schemas later can be chosen.
- When the action of an `UPDATE` or `DELETE` rule is an `INSERT`, the write's
  `RETURNING` can't read its other `FROM` tables (`0A000`). `RETURNING` of
  system columns of a relation with rules is refused too.
- `WITH`, `UNION`, `INTERSECT` and `EXCEPT` aren't accepted in an action.
- Whether a rule uses a column is judged by the column's name appearing
  anywhere in the rule's text (and by `INSERT`s without a column list). So
  `DROP COLUMN` can refuse, or `CASCADE` drop, a rule that PostgreSQL would keep.
- `pg_depend` has a rule's relations, not their columns.
- `EXPLAIN` of a write shows it as it was given, not the rules' actions.
  `EXPLAIN ANALYZE` still carries out the actions.
- A view with `DO ALSO` rules only must still be writable by itself or through
  an `INSTEAD OF` trigger, as in PostgreSQL.
- `pg_get_ruledef()` gives the statement as it was written, names unchanged,
  for actions that join with `JOIN`, call a function in `FROM`, or have
  `ON CONFLICT` or `OVERRIDING`.
