# XML

> Updated 2026-12-25. Update trigger: a change to the `xml` type, the SQL/XML
> functions or XPath.

`xml` and `xml[]` (OIDs 142 and 143) work as in PostgreSQL 17 for tables,
drivers and `COPY`. A value is kept as the text that was written; output drops
the encoding from an XML declaration. The parser is in `crates/xml`. It
checks that a value is well formed, never expands a declared entity and never
reads a file or a URL. Elements may nest 256 deep.

## Type

- Input follows `xmloption` (`SET XML OPTION DOCUMENT | CONTENT`): invalid
  content is 2200N and an invalid document 2200M.
- `text`, `varchar` and `char` cast to `xml` only explicitly; `xml` casts to
  them, and is assigned to a `text` or `varchar` column.
- There is no comparison, so `=`, `ORDER BY`, `DISTINCT`, `GROUP BY`, `UNION`,
  unique constraints and indexes are refused with PostgreSQL's errors.

## Functions

`xmlelement`, `xmlattributes`, `xmlforest`, `xmlconcat`, `xmlpi`, `xmlroot`,
`xmlparse`, `xmlserialize`, `xmlexists`, `IS [NOT] DOCUMENT`, `xmlcomment`,
`xmltext`, `xml`, `xml_is_well_formed`, `xml_is_well_formed_document`,
`xml_is_well_formed_content`, `xmlconcat2`, `xpath`, `xpath_exists` and the
aggregate `xmlagg`. `xmlbinary` chooses how `bytea` is written inside an
element (`base64` or `hex`). Views and stored expressions keep these forms.

## XPath

`xpath`, `xpath_exists` and `XMLEXISTS` take a subset of XPath 1.0:

- axes `child`, `descendant`, `descendant-or-self`, `self`, `parent` and
  `attribute`, with `//`, `.`, `..` and `@`;
- name tests with `*` and prefixes from the namespace argument, `text()`,
  `node()`, `comment()` and `processing-instruction()`;
- predicates, `|`, `or`, `and`, the comparisons and arithmetic;
- `count`, `last`, `position`, `name`, `local-name`, `namespace-uri`,
  `string`, `concat`, `contains`, `starts-with`, `string-length`,
  `normalize-space`, `number`, `boolean`, `not`, `true` and `false`.

Other axes and functions and variables are refused by name (0A000), and so is a
query over a document that declares entities. An expression has at most 256
tokens, and one evaluation a fixed budget of work (54001).

## Differences from PostgreSQL

| Case | PostgreSQL | rattleDB |
|---|---|---|
| DETAIL of 2200M and 2200N | libxml2's report | `line N: reason` |
| `XMLTABLE`, `XMLSERIALIZE ... INDENT` | supported | 0A000 |
| `table_to_xml`, `query_to_xml`, `schema_to_xml` and the rest of that family | supported | 42883 |
| Binary input (`COPY`, binary parameters) | follows `xmloption` | always read as content |
| Namespace URI that is not absolute | warning | none |
| Element nesting | 256, more with libxml2 options | 256 |
