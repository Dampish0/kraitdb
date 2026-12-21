"""Record src/fixtures.rs from the assigned PostgreSQL 17 reference container."""
from pathlib import Path
from collections import Counter
import json
import subprocess

cases = []


def quote(s):
    return "'" + s.replace("'", "''") + "'"


def add(op, subject, pattern, flags="", arg="", kind="syntax"):
    t, p, f = map(quote, (subject, pattern, flags))
    args = arg.split(",")
    a = args[0]
    if op in ("like", "ilike", "similar"):
        name = "similar to" if op == "similar" else op
        q = f"{t} {name} {p} escape {f}"
    elif op == "similar_escape":
        q = f"similar_to_escape({p},{f})"
    elif op == "similar_sub":
        q = f"substring({t} similar {p} escape {f})"
    elif op == "substring":
        q = f"substring({t} from {p})"
    elif op == "match":
        q = f"array_to_string(regexp_match({t},{p},{f}),'|','@')"
    elif op == "matches":
        q = (f"select string_agg(array_to_string(m,'|','@'),';') "
             f"from regexp_matches({t},{p},{f}) m")
    elif op == "replace":
        r = quote(a)
        extra = "" if len(args) == 1 else "," + ",".join(args[1:])
        q = f"regexp_replace({t},{p},{r}{extra},{f})"
    elif op.startswith("split"):
        if op == "split_table":
            q = f"select string_agg(x,'|') from regexp_split_to_table({t},{p},{f}) x"
        else:
            q = f"array_to_string(regexp_split_to_array({t},{p},{f}),'|')"
    elif op == "test":
        q = f"regexp_like({t},{p},{f})"
    elif op == "count":
        q = f"regexp_count({t},{p},{a},{f})"
    else:
        q = f"regexp_{op}({t},{p},{','.join(args[:-1])},{f},{args[-1]})"
    cases.append(([op, subject, pattern, flags, arg], q, kind))


for p in [
    "", "^", "$", "^$", ".", "a+", "a|ab", "ab|a", "(?:ab)*", "(a|)(b)?",
    r"\A.*\Z", r"\m\w+\M", r"\y\w+\y", r"\Y.", r"\D+", r"\d+", r"\s+",
    r"\W+", r"(\w+)\s*(\d*)", r"\u0061", r"\U00000061", r"\x61", r"\141",
    r"\011", r"\n", r"\t", r"\B", "(?i)A+", "(?c)A", "***:a+", "***=a+",
    "(?q)a+", "(?x) a # ignored\n b", "(?s)^.*$", "(?n)^.*$", "(?p)^.*$",
    "(?w)^.*$", r"(?b)\(a\)\1", "(?e)(a+)", "(?#comment)a",
    "a{0}", "a{2}", "a{1,}", "a{0,3}?", "[a-z0-9]+", "[^b]+", "[]-]",
    "[[.a.]]", "[[=a=]]", "[[.tab.]]", "[[.one.]]", "[[:<:]]a[[:>:]]",
    r"[\dA-F]+", r"[^\s\d]+", "(?=ab)a", "(?!ab)a", "(?<=a+)b", "(?<!b)a",
    "(?=(a))(a)", "(?<=(a))(b)", "(?=(?=a)a).", r"(a)\1", r"(.+)\1",
    r"(\w)\1+", r"(a)?b\1", r"(?i)(a)\1", r"(a|b)(a|b)\2\1", r"(a)\1{1,2}",
] + ["[[:" + name + ":]]+" for name in
     "alnum alpha ascii blank cntrl digit graph lower print punct space upper word xdigit".split()]:
    for s in ["", "aaab123", "baba", "A \nabc\t1", "é_-]", "a+aA", "abba"]:
        add("match", s, p)

for p in [
    "(a.*?)(c.*)", "(a.*)(c.*?)", "(a.*?)(c.*)$", "(a.*?)(c.*)|a",
    "(a+?)(a*)", "(a+)(a*?)", "(a+?)(a*?)", "(a*?)(a+)$", "(a|aa)(a?)",
    "((a)|(b))+", "(a|aa)+", "(a|aa)*", "(a*)*", "(a*)+", "(a*?)*",
    "(a*?)+", "(a*?)?", "(a*)??", "(a?)*", "(a+)+", "(a+)*", "(a+?)*",
    "(a+?){2}", "(a+?){1,2}", "(a*){0,3}", "(a*){2,3}", "(a+){2,2}?$",
    "(a+?){2,2}?$", "(a*){1,1}?", "(a.*?){1}(c.*)", "(a.*?){1,1}(c.*)",
    "((a)?b)*", "(a){0}(b)", "(a{1,2}?)(a+)", "(?:(a+?)|aa)(a*)",
    "(.*)(.*)", "(.*?)(.*)", "(.*?)(.*)$", "(.+?)(.)", "(a|ab)(b|)",
    "((.*)b)(.*)", "(a|ab|abc)(.*)", "((?:a|b)*?)(b.*)", "(a|aa)*?$",
]:
    for s in ["", "abcabc", "aaab", "aaaa", "a", "abab"]:
        add("match", s, p, kind="preference")

for p in [r"(a*)*\1", r"(a*)+\1", r"()\1*", r"(a?)*\1", r"(a?)+\1", r"(a|aa)\1a*",
          r"(a*?)\1a*$", r"(a+?)\1a*$", r"(a+)\1a*$", r"()\1+", r"()(\1)*",
          "(a+){2}?$", "(a*){2}?$", "(a+?){2}$", "(a|aa){2,3}?$", "(a+?){0,3}$"]:
    for s in ["aaaa", ""]:
        add("match", s, p, kind="preference")

for p in ["a+", "(?:a+)", "(a+)", "(a+)(.)"]:
    for i in range(4):
        add("substr", "aaabc", p, "", f"1,1,{i}", "functions")
        add("instr", "aaabc", p, "", f"1,1,1,{i}", "functions")

for f in ["", *"bcegimnpqstwx", "ig", "in", "ic", "ci", "gx", "z", "qx"]:
    for op, arg in [("match", ""), ("matches", ""), ("test", ""), ("replace", r"X\&Y"),
                    ("split_array", ""), ("split_table", ""), ("count", "1"),
                    ("instr", "1,1,1,0"), ("substr", "1,1,0")]:
        for p in ["a.", "^a"]:
            add(op, "ABa\nab", p, f, arg, "flags")

for p in ["", "(a)?(b)", "(a+)", "^|$", "x*", "(.)", r"\s*", r"(\d+)"]:
    for s in ["", "éab b22", "aaab"]:
        add("substring", s, p, kind="functions")
        add("matches", s, p, "g", kind="functions")
        for op in ["split_array", "split_table"]:
            add(op, s, p, kind="functions")
        for arg in [r"<\&>\1\2", r"\\\q\0\9", "!", "X,2,0", r"\1Y,1,2"]:
            add("replace", s, p, "g", arg, "functions")
        for arg in ["1,1,0", "2,2,1", "1,1,2", "1,1,9"]:
            add("substr", s, p, "", arg, "functions")
            add("instr", s, p, "", arg[:-1] + "1," + arg[-1], "functions")

for op in ["like", "ilike"]:
    for p, esc in [(p, "\\") for p in ["", "%", "_", "__", "%a_b%", "%ab%a",
                      "a%", "a_b", r"a\%", r"a\_", "\\", "a\\", "%\\", "%a\\",
                      "%%_", "%_a%", "%_a_b_%", "%aaaaab%"]] + [
                      ("a!%", "!"), ("a!_", "!"), ("a!%", ""), ("aé%", "é"), ("%", "xx")]:
        for s in ["", "a", "A", "a%", "a_", "é", "abc", "xA_bX", "aaaaaaba"]:
            add(op, s, p, esc, kind="like")

for p, esc in [(p, "\\") for p in ["", "%", "_", "a|b", "(a|b)%", "%(b|c)+",
                  "%[a-z]_", "a{1,3}", "^.$", "a+", r"\w+", r"a\%", "a\\", "[%_]",
                  "[[:alpha:]%_]", "[]%]", "[[]_%", r'%\"b%\"%',
                  r'\"a\"', r'\"a\"b\"', "a(b)", "a.b", "a^b$"]] + [
                  ('%#"b%#"%', '#'), ('a#"%', '#'), ('#(a#)', '#'), ('a%', ''), ('_%', 'xx')]:
    add("similar_escape", "", p, esc, kind="similar")
    for s in ["", "a", "abc", "a%", "abbc"]:
        add("similar", s, p, esc, kind="similar")
        add("similar_sub", s, p, esc, kind="similar")

for p in ["(", ")", "[", "[a-", "[]", "[a-b-c]", r"[a-\d]", r"[\d-z]", "[[:bad:]]",
          "[[.aa.]]", "[[=aa=]]", r"[\1]", "[a--]", "a{2", "a{2,a}", "a{2,1}",
          "a{256}", "{2}", "*", "^*", "a++", "(?=a)+", "(?", "(?P<a>)", "(?i:a)",
          "(?z)", "***", "***?", "\\", r"\k", r"\1", r"\89", r"\u123", r"\Uffffffff",
          r"\x", r"\c", r"(a)(?=\1)", r"(?=(a))\1", r"(a\1)", "a{2x", "a{2,",
          "a{2,3", "a{2x}", "***x", "[[:a]", "[a-[:alpha:]]", "(?g)a", "(??)"]:
    add("match", "aaab123", p, kind="errors")

for op, arg in [("count", "0"), ("replace", "x,-1,0"), ("replace", "x,1,-1"),
                ("instr", "1,0,0,0"), ("instr", "1,1,2,0"), ("instr", "1,1,1,-1"),
                ("substr", "1,1,-1")]:
    add(op, "a", ".", "", arg, "errors")

sql = """create function pg_temp.checkrx(q text) returns text language plpgsql as $$
declare v text; begin execute 'select ('||q||')::text' into v; return coalesce(v,'~');
exception when others then return sqlstate||' '||sqlerrm;end$$;
"""
sql += "\n".join(f"select to_json(pg_temp.checkrx({quote(q)}));" for _, q, _ in cases)
run = subprocess.run(["docker", "exec", "-i", "rattledb-ref-regex", "psql", "-U", "rattledb",
                      "-XqAt", "-v", "ON_ERROR_STOP=1"], input=sql.encode(), stdout=subprocess.PIPE,
                     check=True)
rows = run.stdout.decode().splitlines()
assert len(rows) == len(cases)
print(Counter(kind for _, _, kind in cases), len(cases))
print(sum(json.loads(v).startswith("22") and " " in json.loads(v) for v in rows), "errors")


def encode(s):
    return s.replace("\n", "↵").replace("\t", "⇥")


records = ["\t".join(map(encode, fields + [json.loads(v)])) for (fields, _, _), v in zip(cases, rows)]
# Keep each string literal small enough for Rattle's proof generator.
body = "\n".join(records)
lines = ["// Generated by record.py on PostgreSQL 17.11, C locale.",
         "pub fn cases() -> String {", "    let mut cases = String::new();"]
for i in range(0, len(body), 600):
    lines.append("    cases.push_str(" + json.dumps(body[i:i+600], ensure_ascii=False) + ");")
lines.extend(["    cases", "}", ""])
Path(__file__).with_name("src").joinpath("fixtures.rs").write_text("\n".join(lines), encoding="utf-8")
