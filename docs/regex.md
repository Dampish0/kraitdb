# Pattern matching in rattleDB

The regex crate uses std and types. It has no SQL or server dependency.
The executor handles SQL NULL propagation, overload selection and set-returning rows.
Every fallible operation returns a `types::SqlError`.

## Calling the library

Compile once with `Regex::compile(pattern, flags)`. `Cache::new(capacity)` provides
an LRU keyed by the exact pattern and flags. `Cache::compile` returns an `Arc<Regex>`
that stays valid after eviction. Capacity is capped at 64 entries. Zero disables it.

For each invocation, call `regex.on(text, cancel)`. The FnMut closure returns true to
cancel. Use `|| false` when no cancellation source is available. The resulting Matcher
borrows the Regex. The cancellation hook is checked on entry and every 1,024 units
of matching work. The executor can map 57014 to its timeout-specific diagnostic.

- `Matcher::search(from)` returns `Option<Captures>`. Span is a pair of zero-based
  character offsets with an exclusive end. Slot 0 holds the whole match.
  A nonparticipating capture is None, distinct from an empty span.
- `regexp_like()` implements `~` with empty flags and `~*` with "i". Negate the
  resulting bool for `!~` and `!~*`. Each function takes flags at compile time.
- `regexp_match()` returns an optional row. `regexp_matches()` returns rows,
  using "g" for all occurrences. Rows omit slot 0 when captures exist.
- `regexp_count(start)`, `regexp_instr(start, n, endoption, subexpr)` and
  `regexp_substr(start, n, subexpr)` use SQL character positions. Start and n
  default to 1, endoption and subexpr to 0. If the pattern has no captures,
  subexpr 1 also selects the whole match, as in PostgreSQL 17.11.
- `regexp_replace(replacement, start, n)` uses None for omitted n. `Some(0)`
  replaces all occurrences. Explicit n overrides "g".
- `regexp_split_to_array()` and `regexp_split_to_table()` both return `Vec<String>`.
- `substring()` implements the POSIX form with empty flags.
- `like(text, pattern, escape, insensitive, cancel)` implements LIKE and ILIKE.
  `like_prefix(pattern, escape)` returns the literal prefix for index planning.
- `similar_to(text, pattern, escape, cancel)` and `substring_similar` with the same
  arguments implement SQL SIMILAR TO and three-part substring. To cache, compile
  `similar_to_escape(pattern, escape)` with empty flags and use regexp_like or substring.
- Escape is `Option<&str>`. None means the default backslash. `Some("")` disables it.

## Execution and limits

A Thompson machine carries one earliest start per instruction per character.
Lookbehind runs forwards and lookahead backwards, recording truth at each
boundary. Nested assertions use the tables of their children. Matching without
backreferences is polynomial, including submatch recovery. After choosing the
overall span, the matcher computes viable suffix boundaries backwards and resolves
concatenations left to right. Required repeats reserve a final capturing copy.

Backreferences use a separate explicit stack. Branching, register copies and
character comparisons share a 500,000-step budget per Matcher. Exhaustion returns
54001. Loop guards prevent empty iterations from repeating indefinitely. Ties
on backreference paths use capture lengths in group order, then program order.
This can differ from Spencer dissection on ambiguous nested paths.

Patterns are limited to 32,768 UTF-8 bytes, 64 levels of grouping, 512 captures,
16,384 instructions including assertions, 65,536 node visits per compilation
pass and 67,108,864 assertion table cells. Excess complexity returns 2201B.
External flag e follows the basic syntax observed on 17.11. Embedded `(?e)`
selects extended syntax. Function-specific rejection of g happens when calling
the method, after compilation, which can affect error order on multiple bad inputs.
Case folding, character classes and word boundaries use ASCII under C collation.
Escapes for non-scalar code points cannot match a PostgreSQL text character.

LIKE scans nonoverlapping pieces separated by percent signs. Literal searches use
KMP. Pieces containing internal underscores use Shift-And, capped at 16,384
characters (256 words per input character) for linear time in subject length.
Anchored pieces, pure literals and exterior underscores have no such cap.

## Reference data

Run `python crates/regex/record.py` from the repository root with the assigned
rattledb-ref-regex PostgreSQL 17 container running to regenerate `src/fixtures.rs`.
The SQL generator records values and primary errors. The test decoder uses ~ for
a missing result, @ for a NULL element, | between cells and semicolons between rows.
The seeded property checks use an independent exhaustive matcher on small expressions
and an anchored regex translation of LIKE. The pathological tests time compilation
and execution together.
