#!/usr/bin/env python3
"""Every index of one database against a table scan (spec 137).

    index-check.py <http endpoint> <user> <password> <namespace> <database>

For each row whose indexed fields all hold a value, the lookup through the
index finds the same rows as the same lookup without it. The values go in as
plain parameters, the only form the planner takes an index for: a lookup by
`$row.code` or by `$parent.code` scans the table whatever `WITH INDEX` says
(3.3.0, measured), and would compare a scan with a scan. So one plan per index
is read first, and an index whose lookup is not an index scan is WRONG rather
than counted as agreeing. Indexes that are not lookups by value (full text,
vectors, counts) and those over an array or a nested path are named as
skipped, and so are tables with no row to look up.

It prints one line for the database, then each index it skipped, defined and
checked, and each WRONG one; it exits non-zero when one is wrong. Written for
`just rehearse upgrade`, and read by other projects at a pinned commit, so it
takes everything about the server as arguments and needs nothing but Python's
own library.
"""

import base64, json, re, sys, urllib.request

if len(sys.argv) != 6:
    raise SystemExit(__doc__)
http, user, password, namespace, db = sys.argv[1:6]
def ask(text):
    request = urllib.request.Request(http + "/sql", data=text.encode(), method="POST", headers={
        "Accept": "application/json", "surreal-ns": namespace, "surreal-db": db,
        "Authorization": "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()})
    return json.load(urllib.request.urlopen(request))
def sql(text):
    answers = ask(text)
    for answer in answers:
        if answer.get("status") != "OK":
            raise SystemExit(f"{db}: {text[:160]}: {answer.get('result')}")
    return [answer["result"] for answer in answers]
checked = rows_checked = 0
skipped, wrong, agreed, defined = [], [], [], []
for table in sorted(sql("INFO FOR DB;")[0]["tables"]):
    info = sql(f"INFO FOR TABLE `{table}`;")[0]
    for name, definition in sorted(info["indexes"].items()):
        defined.append(f"{table}.{name}")
        shape = re.search(r"\bFIELDS (.+?)(?= UNIQUE| COUNT| FULLTEXT| SEARCH| HNSW| MTREE| COMMENT| CONCURRENTLY|$)", definition)
        if not shape or re.search(r"\b(COUNT|FULLTEXT|SEARCH|HNSW|MTREE)\b", definition):
            skipped.append(f"{table}.{name} (not a lookup by value)")
            continue
        fields = [f.strip() for f in shape.group(1).split(",")]
        def array_like(field):
            return re.search(r"\bTYPE .*\b(array|set)\b", info["fields"].get(field, "")) is not None
        if any("*" in f or "[" in f or array_like(f) for f in fields):
            skipped.append(f"{table}.{name} (an array or a nested path)")
            continue
        present = " AND ".join(f"{f} != NONE AND {f} != NULL" for f in fields)
        rows = sql(f"SELECT count() FROM `{table}` WITH NOINDEX WHERE {present} GROUP ALL;")[0]
        rows = rows[0]["count"] if rows else 0
        if rows == 0:
            skipped.append(f"{table}.{name} (no row to look up)")
            continue
        values = "".join(f"LET $v{i} = $row.{f};" for i, f in enumerate(fields))
        same = " AND ".join(f"{f} = $v{i}" for i, f in enumerate(fields))
        plan = sql(f"LET $row = (SELECT * FROM `{table}` WITH NOINDEX WHERE {present} ORDER BY id LIMIT 1)[0];{values}"
                   f"SELECT VALUE id FROM `{table}` WITH INDEX {name} WHERE {same} EXPLAIN;")[-1]
        if "IndexScan" not in json.dumps(plan):
            wrong.append(f"{table}.{name}: the lookup is not an index scan: {json.dumps(plan)[:200]}")
            continue
        answers = ask(f"FOR $row IN (SELECT * FROM `{table}` WITH NOINDEX WHERE {present}) {{ {values}"
                      f"LET $by_index = (SELECT VALUE id FROM `{table}` WITH INDEX {name} WHERE {same});"
                      f"LET $by_scan = (SELECT VALUE id FROM `{table}` WITH NOINDEX WHERE {same});"
                      f"IF array::sort($by_index) != array::sort($by_scan) {{ THROW <string> $row.id + ' by the index ' + <string> $by_index + ', by a scan ' + <string> $by_scan; }}; }};")
        checked += 1
        rows_checked += rows
        agreed.append(f"{table}.{name}")
        if answers[0].get("status") != "OK":
            wrong.append(f"{table}.{name}: {answers[0].get('result')}")
reasons = {}
for line in skipped:
    reason = line[line.index("(") + 1:-1]
    reasons[reason] = reasons.get(reason, 0) + 1
said = ", ".join(f"{count} {reason}" for reason, count in sorted(reasons.items()))
print(f"{db}: {checked} indexes agree with a table scan, row by row, over {rows_checked} rows; skipped {said or 'none'}")
for line in skipped:
    print(f"  skipped {line}")
for line in defined:
    print(f"  defined {line}")
for line in agreed:
    print(f"  checked {line}")
for line in wrong:
    print(f"  WRONG {line}")
raise SystemExit(1 if wrong else 0)
