# Full-text search

rattleDB runs PostgreSQL 17's full-text search: the `tsvector` and `tsquery`
types, the `simple`, `english` and `french` configurations and your own,
matching and ranking, `ts_headline`, generated and trigger-maintained columns, and GIN indexes.
Nothing has to be installed.

```sql
CREATE TABLE doc (
    id serial PRIMARY KEY,
    title text,
    body text,
    search tsvector GENERATED ALWAYS AS (
        setweight(to_tsvector('english', coalesce(title, '')), 'A') ||
        setweight(to_tsvector('english', coalesce(body, '')), 'B')) STORED
);
CREATE INDEX doc_search ON doc USING gin (search);

SELECT id, ts_rank(search, query) AS rank,
       ts_headline('english', body, query)
FROM doc, websearch_to_tsquery('english', '"fat cat" or rat -dog') AS query
WHERE search @@ query
ORDER BY rank DESC;
```

## Types

- `tsvector`: sorted distinct lexemes, each with up to 255 positions (1 to
  16383) weighted `A` to `D`. Text and binary formats, comparison, btree
  indexes, arrays, `COPY`.
- `tsquery`: `&`, `|`, `!`, `<->`, `<N>`, prefix `:*` and weights `:ABCD`.
- `regconfig` and `regdictionary`: the OIDs of configurations and
  dictionaries, written and read as names.

`default_text_search_config` is `pg_catalog.english`, as on the reference
server. `to_tsvector(x)` and the other forms without a configuration read it,
so they are only stable; give the configuration in a generated column or an
index expression.

## Functions and operators

| Group | Names |
|---|---|
| Build | `to_tsvector` (text, `json`, `jsonb`), `json_to_tsvector`, `jsonb_to_tsvector`, `array_to_tsvector`, `to_tsquery`, `plainto_tsquery`, `phraseto_tsquery`, `websearch_to_tsquery` |
| Match | `@@` (`tsvector`, `tsquery`, `text` in all forms) |
| Combine | `\|\|`, `&&`, `!!`, `<->`, `@>`, `<@`, `tsquery_phrase`, `ts_rewrite` (three arguments, or a query that returns the substitutions) |
| Change | `setweight`, `strip`, `ts_delete`, `ts_filter`, `unnest`, `tsvector_to_array`, `length`, `numnode`, `querytree` |
| Rank and show | `ts_rank`, `ts_rank_cd`, `ts_headline` |
| Inspect | `ts_lexize`, `ts_parse`, `ts_token_type`, `ts_debug`, `ts_stat`, `get_current_ts_config` |
| Maintain | the triggers `tsvector_update_trigger` and `tsvector_update_trigger_column` |

`ts_headline` takes `MaxWords`, `MinWords`, `ShortWord`, `HighlightAll`,
`MaxFragments`, `StartSel`, `StopSel` and `FragmentDelimiter`. Over `json` and
`jsonb` it marks each string value and keeps the document's shape.

The query of `ts_rewrite(query, sql)` must be a single `SELECT` of two
`tsquery` columns. It runs as the caller.

## Configurations

```sql
CREATE EXTENSION unaccent;
CREATE TEXT SEARCH CONFIGURATION fr (COPY = french);
ALTER TEXT SEARCH CONFIGURATION fr
    ALTER MAPPING FOR hword, hword_part, word WITH unaccent, french_stem;
```

`CREATE TEXT SEARCH CONFIGURATION` takes `COPY` or `PARSER = default`. `ALTER`
takes `ADD MAPPING`, `ALTER MAPPING` (also `REPLACE`), `DROP MAPPING`,
`RENAME TO`, `OWNER TO` and `SET SCHEMA`; `DROP` and `COMMENT ON` work as in
PostgreSQL. A token type takes up to four of `simple`, `english_stem`,
`french_stem` and `unaccent`, which filters the word for those after it.
Stored generation expressions, defaults, `CHECK` constraints, indexes and views
that name a configuration hold back its `DROP` (`2BP01`).

## Indexes

GIN `tsvector_ops`, the default GIN class of `tsvector`, indexes a column or
an expression and serves `@@`. See [indexes](indexes.md#gin). GiST
`tsvector_ops` serves `@@`, and GiST `tsquery_ops` serves `@>` and `<@` on a
`tsquery` column.

The index is asked for the lexemes that a matching row must hold: every side
of `&` and of a phrase, one side of `|`, and every lexeme with a prefix.
Negation asks for nothing, so a query such as `!cat` reads all of the index.
The heap recheck then applies the whole query, with its phrases and weights.
`ts_rank` ordering is a sort, as in PostgreSQL.

## Catalogs

`pg_ts_parser`, `pg_ts_template`, `pg_ts_dict`, `pg_ts_config` and
`pg_ts_config_map` list the built-in objects with PostgreSQL's OIDs, and user
configurations, so
psql's `\dF` and `\dFd` work.

## Design

- `crates/fts` holds the meaning, with no knowledge of SQL execution: the two
  types and their formats, the default parser, the English (`stem.rs`) and
  French (`french.rs`) Snowball stemmers, written from the published
  descriptions of the algorithms, and their stop words,
  matching, ranking and headlines.
- `crates/engine/src/search.rs` binds and applies the functions and
  operators; `search_documents.rs` handles JSON documents and `ts_rewrite` of
  a query; `search_configs.rs` user configurations; `search_triggers.rs` the two triggers.
- `crates/am/src/gin_search.rs` turns a query into the index's clauses.
- Rows store values in PostgreSQL's binary format under tags 37 (`tsvector`)
  and 38 (`tsquery`).

The stemmers are compared with PostgreSQL's on 4,523 English and 4,269
French words (`crates/fts/src/fixtures.rs`). As in PostgreSQL, words over
1,000 bytes are kept as they are.

## Limits and differences

- Only the `simple`, `english` and `french` configurations are built in,
  with the `default` parser and the `simple`, `english_stem`, `french_stem`
  and (with its extension) `unaccent` dictionaries. PostgreSQL's other
  languages (`arabic` to `yiddish`) raise `42704`.
- `CREATE`, `ALTER` and `DROP TEXT SEARCH DICTIONARY`, `PARSER` and `TEMPLATE`
  raise `0A000`.
- The built-in configurations can't be altered or dropped (`0A000`);
  PostgreSQL lets a superuser.
- Stored expressions keep a configuration's name, so renaming or moving one
  that they name raises `0A000`; PostgreSQL keeps its OID. A configuration
  that only a function body names is not seen as a dependency, as in
  PostgreSQL.
- `pg_depend` lists a configuration's schema but not its dictionaries.
- A binary `regconfig` parameter or COPY number that names a user
  configuration prints as the number until it is read from a table.
- `ALTER ROLE` and `ALTER DATABASE ... SET default_text_search_config` store
  a name that isn't there, with PostgreSQL's notice. At login such a value is
  passed over with a warning. A name without a schema is looked up on the
  `search_path` that the role's and database's settings give (PostgreSQL 17
  warned here even with the schema on the role's path), and `SHOW` prints
  the schema. Missing
  `USAGE` on the schema does not refuse a login or a `SET`, as it does in
  PostgreSQL.
- There is no btree class for `regconfig` beyond that of its OID.
- Of the templates, only `simple` and `snowball` exist (no `ispell`, `synonym`
  or `thesaurus`), and the parser's support functions have no `(internal)`
  description in `\dFp+`.
- Stored expressions and index definitions print `'english'::regconfig` as
  PostgreSQL does, but the other constants and `coalesce` print as rattleDB
  prints any expression, without `::text`.
- The parser follows PostgreSQL on the inputs that were compared. Its rules
  for URLs, file paths and tags in unusual punctuation may differ.
- `ts_headline` chooses the same passage as PostgreSQL in the recorded cases.
  Long documents with many competing passages may differ.
- A GIN index has no pending list, and `gin_fuzzy_search_limit` isn't
  supported.
