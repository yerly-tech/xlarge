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

And `<out prefix>.cells`: `table<TAB>id<TAB>field<TAB>hash of the value`, so
a changed row says which of its fields changed.

`compare` prints what the second snapshot lost or changed of the first, and
exits 1 when any of these is so:

- a guard (an event, a field with an ASSERT, a unique index, a function, a
  table's permissions) is gone or changed;
- a module's `_schema_version` row is gone, added, or carries another version
  or fingerprint: an older build that downgrades a version has rewritten what
  the newer one's schema says it is;
- a row is gone;
- a row changed in anything but the fields a server writes by running
  (`MAY_CHANGE` below), or a row was added to a table a server does not add to
  by being used (`MAY_GROW`). An invoice whose amount changed, or a copy of it
  under another id, is a data change and fails.

What only changed or was added in the definitions is printed and passes.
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


# What a server changes in rows it already has, by running and nothing else:
# a sign-in counts its tries (src/platform/src/identity/opening.rs), a job is
# taken and put down with its next run (src/platform/src/jobs.rs), a session is
# used, the health check beats. Any other field of these tables, a password
# say, is a data change like an invoice's amount.
MAY_CHANGE = {
    "app_user": {"failed_attempts", "locked_until", "trying", "trying_at"},
    "job": {"next_run_at", "next_run_ns", "last_run_at", "last_error", "runs",
            "failures", "locked_by", "locked_until"},
    "session": {"last_used_at"},
    "health_scratch": {"beat"},
}
# The tables a server adds rows to by being used: who signed in, and the
# record of what they did. A row added anywhere else is a data change.
MAY_GROW = {"audit", "session"}
# How many rows of one table a failure lists before it only counts.
LISTED = 12


def cells(path):
    found = collections.defaultdict(dict)
    for table, row, field, hashed in read(path):
        found[(table, row)][field] = hashed
    return found


def compare(before, after):
    broken = False
    was = {(k, t, n): d for k, t, n, d in read(before + ".rules")}
    now = {(k, t, n): d for k, t, n, d in read(after + ".rules")}
    gone_guards, changed_guards, versions, other = [], [], [], []
    for key, definition in sorted(was.items()):
        kind, table, name = key
        label = f"{kind} {table + '.' if table and kind != 'table' else ''}{name}"
        if kind == "version":
            if key not in now:
                versions.append(f"gone: {name} {definition}")
            elif now[key] != definition:
                versions.append(f"changed: {name} was {definition}, now {now[key]}")
        elif key not in now:
            (gone_guards if guard(kind, definition) else other).append(f"gone: {label}")
        elif now[key] != definition:
            line = f"changed: {label}\n      was: {definition[:400]}\n      now: {now[key][:400]}"
            (changed_guards if guard(kind, definition) else other).append(line)
    for key in sorted(set(now) - set(was)):
        kind, table, name = key
        if kind == "version":
            versions.append(f"added: {name} {now[key]}")
        else:
            other.append(f"added: {kind} {table + '.' if table and kind != 'table' else ''}{name}")
    for line in gone_guards + changed_guards:
        print(f"  GUARD {line}")
        broken = True
    for line in versions:
        print(f"  VERSION {line}")
        broken = True
    for line in other:
        print(f"  {line}")

    rows_was = {(t, i): h for t, i, h in read(before + ".rows")}
    rows_now = {(t, i): h for t, i, h in read(after + ".rows")}
    cells_was, cells_now = cells(before + ".cells"), cells(after + ".cells")
    lost = collections.Counter(t for t, i in rows_was if (t, i) not in rows_now)
    changed, added = collections.Counter(), collections.Counter()
    wrong = collections.defaultdict(list)
    for (table, row), hashed in sorted(rows_was.items()):
        if rows_now.get((table, row), hashed) == hashed:
            continue
        changed[table] += 1
        was_row, now_row = cells_was.get((table, row), {}), cells_now.get((table, row), {})
        fields = sorted(f for f in set(was_row) | set(now_row) if was_row.get(f) != now_row.get(f))
        # A row whose fields cannot be told apart is not known to have changed
        # only where a server writes.
        unexpected = [f for f in fields if f not in MAY_CHANGE.get(table, set())] if fields else ["?"]
        if unexpected:
            wrong[table].append(f"ROW CHANGED: {row}: {', '.join(unexpected)}")
    for table, row in sorted(set(rows_now) - set(rows_was)):
        added[table] += 1
        if table not in MAY_GROW:
            wrong[table].append(f"ROW ADDED: {row}")
    for table, count in sorted(lost.items()):
        print(f"  ROWS GONE: {table}: {count} of {sum(1 for t, _ in rows_was if t == table)}")
        broken = True
    for table, lines in sorted(wrong.items()):
        for line in lines[:LISTED]:
            print(f"  {line}")
        if len(lines) > LISTED:
            print(f"  ... and {len(lines) - LISTED} more in {table}")
        broken = True
    for table, count in sorted(changed.items()):
        print(f"  rows changed: {table}: {count}")
    for table, count in sorted(added.items()):
        print(f"  rows added: {table}: {count}")
    print(f"  {len(was)} definitions and {len(rows_was)} rows before; "
          f"{len(gone_guards) + len(changed_guards)} guards gone or changed, "
          f"{len(versions)} schema versions gone, added or changed, "
          f"{sum(lost.values())} rows gone, {sum(changed.values())} changed, {sum(added.values())} added, "
          f"{sum(len(lines) for lines in wrong.values())} of those not what a server does by running")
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

def hashed(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, default=str).encode()).hexdigest()[:16]


with open(out + ".rows", "w") as whole, open(out + ".cells", "w") as each:
    for table in tables:
        rows = sql(f"SELECT * FROM `{table}` WITH NOINDEX;")[0]
        for row in rows:
            whole.write(f"{table}\t{row.get('id')}\t{hashed(row)}\n")
            for field, value in sorted(row.items()):
                each.write(f"{table}\t{row.get('id')}\t{field}\t{hashed(value)}\n")
