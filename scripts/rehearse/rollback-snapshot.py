#!/usr/bin/env python3
"""What one database holds, as two files a rollback can be compared by.

    rollback-snapshot.py <http endpoint> <user> <password> <namespace> <database> <out prefix>
    rollback-snapshot.py compare <before prefix> <after prefix>

Writes `<out prefix>.rules`: every definition the database carries, one per
line, `kind<TAB>table<TAB>name<TAB>definition` — tables, fields, events,
indexes, functions, params, analyzers, and the `_schema_version` row of each
module (its version and fingerprint, not when it was applied). And
`<out prefix>.rows`: every row of every table, `table<TAB>id<TAB>hash of the
row`, so a row that is gone, a row that changed and a row that is new can be
told apart.

Written for `just rehearse rollback`, which compares what the newer build left
with what the older one leaves after it. It needs nothing but Python's own
library, like `index-check.py` beside it.

`compare` prints what the second snapshot lost or changed of the first: a
guard (an event, a field with an ASSERT, a unique index, a function, a table's
permissions) gone or changed, a row gone, then what merely changed or was
added. It exits 1 when a guard or a row of the first is not in the second as
it was, and 0 otherwise.
"""

import base64, collections, hashlib, json, sys, urllib.request


def read(path):
    with open(path) as f:
        return [line.rstrip("\n").split("\t") for line in f if line.strip()]


def guard(kind, definition):
    if kind in ("event", "function"):
        return True
    if kind == "field":
        return " ASSERT " in f" {definition} " or " READONLY" in definition
    if kind == "index":
        return " UNIQUE" in definition
    if kind == "table":
        return " PERMISSIONS " in f" {definition} "
    return False


def compare(before, after):
    broken = False
    was = {(k, t, n): d for k, t, n, d in read(before + ".rules")}
    now = {(k, t, n): d for k, t, n, d in read(after + ".rules")}
    gone_guards, changed_guards, other = [], [], []
    for key, definition in sorted(was.items()):
        kind, table, name = key
        label = f"{kind} {table + '.' if table and kind != 'table' else ''}{name}"
        if key not in now:
            (gone_guards if guard(kind, definition) else other).append(f"gone: {label}")
        elif now[key] != definition:
            line = f"changed: {label}\n      was: {definition[:400]}\n      now: {now[key][:400]}"
            (changed_guards if guard(kind, definition) else other).append(line)
    for key in sorted(set(now) - set(was)):
        kind, table, name = key
        other.append(f"added: {kind} {table + '.' if table and kind != 'table' else ''}{name}")
    for line in gone_guards + changed_guards:
        print(f"  GUARD {line}")
        broken = True
    for line in other:
        print(f"  {line}")

    rows_was = {(t, i): h for t, i, h in read(before + ".rows")}
    rows_now = {(t, i): h for t, i, h in read(after + ".rows")}
    lost = collections.Counter(t for t, i in rows_was if (t, i) not in rows_now)
    changed = collections.Counter(t for (t, i), h in rows_was.items() if rows_now.get((t, i), h) != h)
    added = collections.Counter(t for t, i in rows_now if (t, i) not in rows_was)
    for table, count in sorted(lost.items()):
        print(f"  ROWS GONE: {table}: {count} of {sum(1 for t, _ in rows_was if t == table)}")
        broken = True
    for table, count in sorted(changed.items()):
        print(f"  rows changed: {table}: {count}")
    for table, count in sorted(added.items()):
        print(f"  rows added: {table}: {count}")
    print(f"  {len(was)} definitions and {len(rows_was)} rows before; "
          f"{len(gone_guards) + len(changed_guards)} guards gone or changed, "
          f"{sum(lost.values())} rows gone, {sum(changed.values())} changed, {sum(added.values())} added")
    raise SystemExit(1 if broken else 0)


if len(sys.argv) == 4 and sys.argv[1] == "compare":
    compare(sys.argv[2], sys.argv[3])
if len(sys.argv) != 7:
    raise SystemExit(__doc__)
http, user, password, namespace, db, out = sys.argv[1:7]


def sql(text):
    request = urllib.request.Request(http + "/sql", data=text.encode(), method="POST", headers={
        "Accept": "application/json", "surreal-ns": namespace, "surreal-db": db,
        "Authorization": "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()})
    answers = json.load(urllib.request.urlopen(request))
    for answer in answers:
        if answer.get("status") != "OK":
            raise SystemExit(f"{db}: {text[:160]}: {answer.get('result')}")
    return [answer["result"] for answer in answers]


def one_line(text):
    return " ".join(str(text).split())


rules = []
info = sql("INFO FOR DB;")[0]
for kind in ("functions", "params", "analyzers"):
    for name, definition in sorted((info.get(kind) or {}).items()):
        rules.append((kind[:-1], "", name, one_line(definition)))
tables = sorted(info.get("tables") or {})
for table in tables:
    rules.append(("table", table, table, one_line(info["tables"][table])))
    described = sql(f"INFO FOR TABLE `{table}`;")[0]
    for kind in ("fields", "events", "indexes"):
        for name, definition in sorted((described.get(kind) or {}).items()):
            rules.append((kind[:-1] if kind != "indexes" else "index", table, name, one_line(definition)))
if "_schema_version" in tables:
    for row in sql("SELECT module, version, fingerprint FROM _schema_version;")[0]:
        rules.append(("version", "_schema_version", str(row.get("module")),
                      f"{row.get('version')} {row.get('fingerprint')}"))
with open(out + ".rules", "w") as f:
    for line in sorted(rules):
        f.write("\t".join(line) + "\n")

with open(out + ".rows", "w") as f:
    for table in tables:
        rows = sql(f"SELECT * FROM `{table}` WITH NOINDEX;")[0]
        for row in rows:
            body = json.dumps(row, sort_keys=True, default=str)
            f.write(f"{table}\t{row.get('id')}\t{hashlib.sha256(body.encode()).hexdigest()[:16]}\n")
