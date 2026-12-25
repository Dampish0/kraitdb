# Extensions

`CREATE EXTENSION [IF NOT EXISTS] name [[WITH] SCHEMA s] [VERSION v]` installs
one of the built-in extensions below. There are no extension files or shared
libraries: the code is part of the server, and installing only makes it
visible. Any other name gives `0A000 extension "x" is not available`.

| Extension | Version | Trusted |
|---|---|---|
| `bloom` ([indexes](indexes.md#bloom)) | 1.0 | no (superuser) |
| `btree_gin` ([indexes](indexes.md#btree_gin)) | 1.3 | yes |
| `btree_gist` ([indexes](indexes.md)) | 1.7 | yes |
| `citext` | 1.6 | yes |
| `fuzzystrmatch` | 1.2 | yes |
| `hstore` | 1.8 | yes |
| `ltree` | 1.3 | yes |
| `pg_stat_statements` ([statistics](statistics.md#pg_stat_statements)) | 1.11 | no (superuser) |
| `pg_trgm` | 1.6 | yes |
| `pgcrypto` | 1.3 | yes |
| `tablefunc` | 1.0 | yes |
| `unaccent` | 1.1 | yes |
| `uuid-ossp` | 1.1 | yes |

A trusted extension needs `CREATE` on the database. The installed state is
catalog tag 247 in the database's own catalog, so extensions are per database,
survive restarts, appear on standbys and are copied by
`CREATE DATABASE ... TEMPLATE`.

Until its extension is installed a function does not exist: a call gives
`42883`. `DROP EXTENSION [IF EXISTS] name, ...` needs a superuser. It refuses
with `2BP01`, naming each object in the DETAIL, while columns, defaults,
generated columns, check constraints, indexes, views, functions, domains or
composite types use what the extension provides.

`pg_extension`, `pg_available_extensions`, `pg_available_extension_versions`
and, for the functions of installed extensions, `pg_proc` describe them.

## Schemas

Without `SCHEMA`, an extension goes into the first schema of `search_path`
(`3F000` if there is none). Its functions, types, operators and operator
classes are found through `search_path` or by qualified name, including
`OPERATOR(s.%)` and `s.gin_trgm_ops`, and naming the schema of a function
needs `USAGE` on it. Stored views, defaults, constraints, indexes, policies,
trigger conditions and `BEGIN ATOMIC` bodies keep working when the extension
moves, and `pg_get_viewdef` shows the schema it is in now. citext's
comparisons and patterns and hstore's `=` and `<>` can be written as
`OPERATOR(s.=)`, as `pg_dump` does.

`ALTER EXTENSION x SET SCHEMA s` moves one (`plpgsql` can't: `0A000`), and
`ALTER EXTENSION x UPDATE [TO v]` reports that the only version is installed
(`22023` for another). `DROP SCHEMA` lists the extensions of the schema and
`CASCADE` drops them.

Differences from PostgreSQL: a function of your own with the same signature
replaces the extension's instead of failing with `42723`; citext's `=` ignores
case even when its schema isn't on the path; `pg_get_indexdef` leaves out the
schema of an extension's operator class; `ALTER EXTENSION ... ADD` and `DROP`
don't exist, and the extension's member objects have no `pg_depend` rows and
can't be altered one by one (`0A000`).

The schema of an extension outside `public` is catalog tag 159, so a server
without it refuses such a directory. With every extension in `public` there
is no such record.

## uuid-ossp

`uuid_nil`, `uuid_ns_dns`, `uuid_ns_url`, `uuid_ns_oid`, `uuid_ns_x500`,
`uuid_generate_v1`, `v1mc`, `v3`, `v4` and `v5`. Version 1 and 1mc always use
a random multicast node: the server's MAC address is never read, so `v1`
behaves as `v1mc`.

## pgcrypto

- `digest` and `hmac` with `md5`, `sha1`, `sha224`, `sha256`, `sha384`,
  `sha512`.
- `gen_random_bytes` (`gen_random_uuid` is built in without the extension).
- `crypt` and `gen_salt` for `bf` (`$2a$`, `$2x$`) and `md5` (`$1$`). `des`
  and `xdes` give `0A000`, and so does a salt that would select DES.
  `$2x$` with a non-ASCII password gives `0A000`.
- `encrypt`, `decrypt`, `encrypt_iv`, `decrypt_iv` with AES, `cbc` (default)
  or `ecb`, `pad:pkcs` (default) or `pad:none`. `bf` gives `0A000`.
- `armor`, `dearmor` and every `pgp_*` function give `0A000`.

## citext

A type of its own (OID 15500, array 15501), in the database only while the
extension is installed. Values are stored as written. `=`, ordering,
`DISTINCT`, `GROUP BY`, joins, unique and hash indexes, `LIKE`, `~` and
`replace`, `strpos`, `split_part`, `translate`, `regexp_match`,
`regexp_replace` and `regexp_split_to_array` ignore case, folding as `lower()`
does (ASCII letters). Other text functions take the value as `text` and return
`text`. A comparison with a `text` or `varchar` value is case-sensitive.

## hstore

A type of its own (OID 15502, array 15503), in the database only while the
extension is installed. Text and binary input and output, `->`, `=>`, `||`,
`-`, `?`, `?&`, `?|`, `@>`, `<@`, `#=`, `%%`, `%#`, subscripts `h['k']` to
read and assign, `hstore`, `akeys`, `avals`, `skeys`, `svals`, `each`,
`slice`, `delete`, `defined`, `exist`, `populate_record`,
`hstore_to_array`, `hstore_to_matrix`, `hstore_to_json[b][_loose]`, casts to
`json` and `jsonb` and from `text[]`, `=` with btree and hash indexes,
`DISTINCT` and `GROUP BY`, and GIN `gin_hstore_ops`. Rows store it with tag
41. `tests/e2e/cases/ext_hstore.sql` records PostgreSQL 17's answers.

A GiST index with `gist_hstore_ops` gives `0A000`.

## ltree

The types `ltree` (OID 16330), `lquery` (16332) and `ltxtquery` (16334) and
their arrays, in the database only while the extension is installed, with
text and binary input and output (a version byte, then the text). Labels are
ASCII letters, digits, `_` and `-`, as in PostgreSQL under the `C` locale.

- `=`, `<>`, `<`, `<=`, `>`, `>=`, `@>`, `<@`, `~`, `?`, `@` and `||`; the
  `ltree[]` forms `@>`, `<@`, `~`, `?`, `@`, `?@>`, `?<@`, `?~` and `?@`; and
  the `^` spellings (`^@>`, `^~`, ...).
- `subltree`, `subpath`, `nlevel`, `index`, `text2ltree`, `ltree2text`,
  `lca` (of up to 8 paths or of an array), `hash_ltree` and
  `hash_ltree_extended`.
- btree and hash indexes over `ltree` and `ltree[]`, and GiST with
  `gist_ltree_ops` and `gist__ltree_ops`. The GiST classes read the whole
  column; `siglen` is accepted and has no effect.

Rows store the three types with tags 54 to 56.
`tests/e2e/cases/ext_ltree.sql` and `ext_ltree_index.sql` record
PostgreSQL 17's answers.

Where it differs: an `ltxtquery` nested more than 6,000 parentheses deep is
`54001`, where PostgreSQL's limit is its stack depth.

## unaccent

`unaccent(text)` and `unaccent('unaccent', text)` with PostgreSQL's default
rules (1,650 characters).

## fuzzystrmatch

`levenshtein`, `levenshtein_less_equal`, `soundex`, `text_soundex`,
`difference`, `metaphone`, `dmetaphone` and `dmetaphone_alt`.
`daitch_mokotoff` is not provided.

## pg_trgm

`similarity`, `word_similarity`, `strict_word_similarity`, `show_trgm`,
`set_limit`, `show_limit`, the operators `%`, `<%`, `%>`, `<<%`, `%>>`,
`<->`, `<<->`, `<->>`, `<<<->`, `<->>>`, and the settings
`pg_trgm.similarity_threshold`, `pg_trgm.word_similarity_threshold` and
`pg_trgm.strict_word_similarity_threshold`. Words are runs of ASCII letters
and digits, lower-cased, as in PostgreSQL under the `C` locale.

A GIN index with `gin_trgm_ops` serves `LIKE`, `ILIKE`, `=`, `%`, `<%` and
`<<%` against a constant. A pattern that fixes no trigram (`'%ab%'`) is read
sequentially.

## tablefunc

`normal_rand`, `crosstab(text)`, `crosstab(text, int)`,
`crosstab(text, text)`, `crosstab2`, `crosstab3` and `crosstab4` with their
row types `tablefunc_crosstab_2` to `_4`, and `connectby` in its six forms.

The queries in the arguments run as the caller, in the caller's transaction,
and count as reads of their tables. Only `SELECT` runs; another command gives
`0A000`. `crosstab` and `connectby` need a column definition list, whose types
and modifiers have to match what the query returns. They are for `FROM`: in a
select list they give `0A000`, as in PostgreSQL.

`connectby` stops with `42P19` on a loop in the data, and with `54001` below
5,000 levels when `max_depth` doesn't stop it first. The rows it keeps count
against the query's memory.

`tests/e2e/cases/ext_tablefunc.sql` records PostgreSQL 17's answers.

Where it differs:

- An error inside an argument query carries no `QUERY` or `LINE` of its own.
- A domain over a column of the argument query is not seen, so a column
  definition with a domain type never matches.
- The row types can't be renamed, altered or given another owner (`0A000`).
- A function of your own with the name and arguments of one of these can be
  created, and is the one called; PostgreSQL gives `42723`.

## Differences from PostgreSQL

- Where an extension's schema is not on `search_path`, `=` and the other
  comparisons of `citext` still ignore case; PostgreSQL compares as `text`.
  Error messages for operators used there can differ.
- `pg_stat_statements`' views answer to their unqualified names wherever the
  extension is.
- `pg_get_functiondef` of an extension function gives the function's own name
  as its C symbol, which in PostgreSQL can differ. `pg_get_indexdef` prints
  an extension's operator class without its schema.
- `pg_opclass` and `pg_operator` rows are not moved with an extension.
- `DROP EXTENSION ... CASCADE` drops the views, indexes, constraints, column
  defaults, columns, routines and domains that use the extension, as far as
  `DROP EXTENSION` finds them (below). The notice lists these objects, not the
  ones that go with them in turn, such as a view on a dropped view, and their
  order can differ.
- Dependencies are found from the stored definitions when `DROP EXTENSION`
  runs, not from `pg_depend`. PL/pgSQL and quoted SQL function bodies are not
  searched, as in PostgreSQL.
- citext has no `citext_pattern_ops`, and `regexp_matches`,
  `regexp_split_to_table` match it case-sensitively.
- `unaccent()` takes the dictionary's name as text. The `unaccent`
  [text search](search.md#configurations) dictionary has OID 16300, and
  `DROP EXTENSION` is held back by the configurations that use it.
- A levenshtein distance over `levenshtein_less_equal`'s bound comes back as
  the bound plus one.
- `gist_trgm_ops` narrows as `gin_trgm_ops` does, and no index orders by
  distance. It has no `pg_amop` or `pg_amproc` rows.
  `~` and `~*` are not served by the index. The `*_op` functions behind the
  operators are not callable by name. The three thresholds are listed in
  `pg_settings` before the extension is used.
- `string_agg(c, ',' ORDER BY c)` over a citext column orders the values
  ignoring case; PostgreSQL orders them as the `text` it converted them to.
- A domain or composite type may name `citext` without the extension.
- A view or function that uses `%` between two columns or parameters does
  not hold back `DROP EXTENSION pg_trgm`: without a string literal beside it,
  it cannot be told from modulo.
- `SELECT set_limit(x), show_limit()` shows the threshold from before the call.
- `'a' <-> 'b'`, with both sides untyped, is `42883`, not `42725`.
- `ALTER EXTENSION ... ADD`/`DROP` and `pg_depend` rows for members are
  absent, and `\dx+` lists nothing. Every extension belongs to the bootstrap
  superuser, so only a superuser alters or drops one.
