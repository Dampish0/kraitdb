#!/usr/bin/env python3
"""Reproduce the baseline failure attribution in docs/compat.md from a check log."""

from collections import Counter
import json
from pathlib import Path
import sys


def cause(row):
    """Use the first blocker for mixed probes and the fixture for dependent failures."""
    feature = row["feature"]
    sql = row["sql"]
    actual = row["actual"]
    if sql.startswith("SELECT extract("):
        return "EXTRACT"
    if " AT TIME ZONE " in sql:
        return "AT TIME ZONE"
    if "functions in FROM" in actual:
        return "functions in FROM"
    if "arrays is not supported" in actual or "array comparisons" in actual:
        return "arrays"
    if "version();" in sql:
        return "version banner"
    if sql.startswith("START TRANSACTION"):
        return "START TRANSACTION tag"
    if feature == "isolation and locking":
        # The SELECT/UPDATE and COMMIT differences follow rejected SHOW or SET.
        return "row locks" if " FOR " in sql else "session settings"
    if "current_setting(" in sql:
        return "session settings"
    if feature == "relation catalogs":
        if row["sqlstate"] == "42P01":
            return actual.split('"')[1].split(".")[-1]
        if "OPERATOR(" in sql:
            return "OPERATOR syntax"
        if "CURRENT_USER" in actual:
            return "session identity"
        if "regclass" in actual:
            return "regclass lookup"
        return "catalog functions"
    if feature in ("character types", "text functions"):
        if "_length(" in sql:
            return "text length functions"
        if "overlay(" in sql:
            return "OVERLAY"
        return "text functions"
    if feature == "conditional expressions":
        return "CASE type diagnostic" if row["sqlstate"] else "CASE column name"
    if feature == "string syntax":
        return "Unicode escapes" if "U&" in sql else "NUL diagnostic"
    if feature == "recursive and materialized CTEs":
        return "recursive CTEs" if "RECURSIVE" in sql else "writable CTEs"
    if feature == "DML joins" and "multiple-column" in actual:
        return "tuple assignment"
    if feature == "table variants":
        # Pair each statement with the cleanup that still sees no table.
        return {38: "temporary and unlogged tables", 40: "temporary and unlogged tables",
                42: "CREATE TABLE AS", 44: "partitioning", 46: "generated columns"}.get(
                    row["statement"] // 2 * 2, feature)
    if feature == "aggregate extensions":
        return "aggregate options" if row["sqlstate"] == "0A000" else "additional aggregates"
    return {"int4": "bitwise operators", "int8": "bitwise operators",
            "base tables": "primary key positions", "INSERT": "hexadecimal literals",
            "transaction blocks": "START TRANSACTION tag", "projection and predicates": "COLLATE",
            "type catalogs": "pg_type"}.get(feature, feature)


if __name__ == "__main__":
    counts = Counter()
    with Path(sys.argv[1]).open(encoding="utf8") as log:
        for line in log:
            row = json.loads(line)
            if row["status"] != "pass":
                counts[cause(row)] += 1
    for name, count in counts.most_common():
        print(f"{count:4}  {name}")
