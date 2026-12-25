"""Random workloads for hash, GIN and GiST indexes.

Each scenario names a column type, the index to build and generators for
values and WHERE clauses. tests/crash/indexes.py compares an indexed table
with an identical unindexed one on rattleDB; tests/e2e/am_diff.py also compares
rattleDB with PostgreSQL 17.
"""
import json


def maybe_null(rng, f):
    return "null" if rng.randrange(12) == 0 else f()


def ints(rng):
    return str(rng.randint(-5, 5))


def texts(rng):
    return "'" + rng.choice(["", "a", "A", "ab", "b", "ba", "zz", "x y", "é"]) + "'"


def numerics(rng):
    return "'" + rng.choice(["1", "1.0", "1.00", "-0", "0.0", "2.5", "2.50", "NaN", "Infinity", "-Infinity"]) + "'"


def scalar(rng):
    return rng.choice([1, 2, 2.0, "a", "b", "", True, False, None])


def document(rng, depth=0):
    roll = rng.randrange(10)
    if depth > 1 or roll < 3:
        return scalar(rng)
    if roll < 5:
        return [document(rng, depth + 1) for _ in range(rng.randrange(4))]
    return {rng.choice("abc"): document(rng, depth + 1) for _ in range(rng.randrange(4))}


def jsonb(rng):
    text = json.dumps(document(rng), ensure_ascii=False).replace("'", "''")
    return f"'{text}'::jsonb"


def keys(rng):
    picked = [rng.choice(["a", "b", "c", "d", "1", ""]) for _ in range(rng.randrange(4))]
    return "array[" + ",".join(f"'{k}'" for k in picked) + "]::text[]"


def int_array(rng):
    items = [rng.choice(["0", "1", "2", "3", "4", "5", "null"]) for _ in range(rng.randrange(5))]
    return "'{" + ",".join(items) + "}'::int[]"


def text_array(rng):
    items = [rng.choice(["a", "b", "c", "ab", '""', "null"]) for _ in range(rng.randrange(4))]
    return "'{" + ",".join(items) + "}'::text[]"


def int_range(rng, lo=-20, hi=40):
    if rng.randrange(15) == 0:
        return "'empty'::int4range"
    a = rng.randint(lo, hi)
    b = a + rng.choice([0, 1, 1, 2, 3, 5, 9, 30, 200])
    left = "" if rng.randrange(12) == 0 else str(a)
    right = "" if rng.randrange(12) == 0 else str(b)
    return f"'{rng.choice('[(')}{left},{right}{rng.choice(')]')}'::int4range"


def ts_range(rng):
    if rng.randrange(15) == 0:
        return "'empty'::tsrange"
    day = rng.randint(1, 25)
    hours = rng.choice([1, 6, 24, 48, 24 * 7, 24 * 60])
    start = f"2024-01-{day:02} {rng.randrange(24):02}:00"
    right = "" if rng.randrange(12) == 0 else f"'{start}'::timestamp + interval '{hours} hours'"
    upper = right if right else "null"
    return f"tsrange('{start}', {upper}, '{rng.choice(['[)', '[]', '()'])}')"


def date_range(rng):
    day = rng.randint(1, 25)
    return f"daterange('2024-02-{day:02}', '2024-02-{day:02}'::date + {rng.choice([1, 2, 5, 40])})"


def multirange(rng):
    parts = [int_range(rng).replace("::int4range", "") for _ in range(rng.randrange(3))]
    return "int4multirange(" + ",".join(p + "::int4range" for p in parts) + ")"


def one_of(*options):
    return lambda rng, col: rng.choice(options)(rng, col)


def equal(make):
    return lambda rng, col: rng.choice([f"{col} = {make(rng)}", f"{make(rng)} = {col}"])


def binary(ops, make):
    return lambda rng, col: f"{col} {rng.choice(ops)} {make(rng)}"


RANGE_OPS = ["&&", "@>", "<@", "<<", ">>", "&<", "&>", "-|-", "="]

SCENARIOS = [
    ("hash int", "int", "using hash (a)", ints, equal(ints)),
    ("hash text", "text", "using hash (a)", texts, equal(texts)),
    ("hash numeric", "numeric", "using hash (a)", numerics, equal(numerics)),
    ("gin jsonb_ops", "jsonb", "using gin (a)", jsonb,
     one_of(binary(["@>"], jsonb), binary(["?"], lambda r: "'" + r.choice("abcd1") + "'"),
            binary(["?|", "?&"], keys))),
    ("gin jsonb_path_ops", "jsonb", "using gin (a jsonb_path_ops)", jsonb, binary(["@>"], jsonb)),
    ("gin int[]", "int[]", "using gin (a)", int_array, binary(["&&", "@>", "<@", "="], int_array)),
    ("gin text[]", "text[]", "using gin (a) with (fastupdate = off)", text_array,
     binary(["&&", "@>", "<@", "="], text_array)),
    ("gin btree_gin int", "int", "using gin (a)", ints,
     one_of(binary(["=", "<", "<=", ">", ">="], ints), lambda r, c: f"{c} in ({ints(r)},{ints(r)})",
            lambda r, c: f"{c} between {ints(r)} and {ints(r)}")),
    ("gist int4range", "int4range", "using gist (a)", int_range,
     one_of(binary(RANGE_OPS, int_range), binary(["@>"], lambda r: str(r.randint(-25, 45))),
            lambda r, c: f"{r.randint(-25, 45)} <@ {c}", lambda r, c: f"{int_range(r)} && {c}")),
    ("gist tsrange", "tsrange", "using gist (a)", ts_range, binary(RANGE_OPS, ts_range)),
    ("gist daterange", "daterange", "using gist (a) with (buffering = on)", date_range,
     binary(RANGE_OPS, date_range)),
    ("gist int4multirange", "int4multirange", "using gist (a)", multirange,
     one_of(binary(["&&", "@>", "<@", "="], multirange), binary(["&&", "@>"], int_range),
            binary(["@>"], lambda r: str(r.randint(-25, 45))))),
    ("gist btree_gist", "int4range", "using gist (b, a)", int_range,
     lambda r, c: f"b = {r.randint(-5, 5)} and {c} && {int_range(r)}"),
]


def workload(rng, scenario, rows):
    """Yield (setup statements, list of (kind, sql)) for one scenario.

    kind is "q" for a query whose rows are compared and "m" for a mutation
    applied to every table. Tables are named by the caller via {t}.
    """
    name, ty, using, make, where = scenario
    values = [f"({i},{maybe_null(rng, lambda: make(rng))},{rng.randint(-5, 5)})" for i in range(rows)]
    create = [f"create table {{t}}(id int, a {ty}, b int)",
              "insert into {t} values " + ",".join(values)]
    steps = []
    for _ in range(rng.randint(10, 16)):
        if rng.randrange(4) == 0:
            pick = rng.randrange(rows + 10)
            steps.append(("m", rng.choice([
                f"update {{t}} set a = {maybe_null(rng, lambda: make(rng))} where id = {pick}",
                f"update {{t}} set b = b + 1 where id % 7 = {pick % 7}",
                f"delete from {{t}} where id = {pick}",
                f"insert into {{t}} values ({rows + pick}, {maybe_null(rng, lambda: make(rng))}, {pick % 5})",
            ])))
        else:
            cond = where(rng, "a")
            if rng.randrange(5) == 0:
                cond += f" and id % 3 <> {rng.randrange(3)}"
            steps.append(("q", f"select id from {{t}} where {cond} order by id"))
    return name, using, create, steps
