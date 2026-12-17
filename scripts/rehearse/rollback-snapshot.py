#!/usr/bin/env python3
"""What one database holds, as two files a rollback can be compared by.

    rollback-snapshot.py <http endpoint> <user> <password> <namespace> <database> <out prefix>
    rollback-snapshot.py compare <before prefix> <after prefix>
    rollback-snapshot.py same <first prefix> <second prefix>
    rollback-snapshot.py menu < <answer to shell.describe>
    rollback-snapshot.py baseline <screens N opened> <out: main screens> <tenant>...
    rollback-snapshot.py hash < <a JSON value>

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

A hash is taken of the database's JSON with every number as it was written:
a decimal is never read as a float, so two amounts that differ in their
twentieth digit hash apart. `hash` prints the hash of the JSON value it reads.

`compare` prints what the second snapshot lost or changed of the first, and
exits 1 when any of these is so:

- a guard (an event, a field with an ASSERT, a unique index, a function, a
  table's permissions) is gone or changed;
- a module's `_schema_version` row is gone, added, or carries another version
  or fingerprint: an older build that downgrades a version has rewritten what
  the newer one's schema says it is;
- a row is gone, other than a counter the door clears (`COUNTERS`);
- a row changed in anything but the fields a server writes by running
  (`MAY_CHANGE` below), or a row was added to a table a server does not add to
  by being used (`MAY_GROW`). An invoice whose amount changed, or a copy of it
  under another id, is a data change and fails.

What only changed or was added in the definitions is printed and passes.

`same` exits 0 when the two `.rules` files hold the same definitions, schema
versions and fingerprints included, and 1 otherwise, printing the first lines
that differ. A file that is missing or empty fails: a snapshot that was never
written is not a database that kept its definitions.

`menu` reads a server's answer to `shell.describe` and prints the screens its
menu offers, one per line. An answer with no menu in it (a refusal, an error
page, nothing) or a menu with no screen exits 1: a workspace whose menu could
not be read has no screens to rehearse, not zero screens that all passed.

`baseline` reads what N answered for each screen of each workspace's menu
(`tenant screen status code`, one per line) and writes the screens N opened,
`tenant screen`, as the main screens the rollback asks again. It prints
`NO BASELINE: <tenant>` for a workspace that brings none of its own, and
`SERVER ERROR: ...` for a screen N answered with a 5xx or not at all, and
exits 1 for either. A screen that answered 4xx needs a record or another
context to open; it is printed as `needs a context: ...` and left out.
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
# used, the health check beats. A user's `updated_at` is `VALUE time::now()`
# in the schema, so counting a try stamps it too (measured, 2026-12-16). Any
# other field of these tables, a password say, is a data change like an
# invoice's amount.
MAY_CHANGE = {
    "app_user": {"failed_attempts", "locked_until", "trying", "trying_at", "updated_at"},
    "job": {"next_run_at", "next_run_ns", "last_run_at", "last_error", "runs",
            "failures", "locked_by", "locked_until"},
    "session": {"last_used_at"},
    "health_scratch": {"beat"},
}
# The tables a server adds rows to by being used: who signed in, and the
# record of what they did. A row added anywhere else is a data change.
MAY_GROW = {"audit", "session"}
# Counters per window of time that the door keeps and clears itself once the
# window has gone by (`door_count`, `call_count` in the tenant schema): a run
# that crosses a window adds one and loses an old one. Measured, 2026-12-16.
COUNTERS = {"door_count", "call_count"}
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
    lost = collections.Counter(t for t, i in rows_was if (t, i) not in rows_now and t not in COUNTERS)
    changed, added = collections.Counter(), collections.Counter()
    wrong = collections.defaultdict(list)
    for (table, row), hashed in sorted(rows_was.items()):
        if rows_now.get((table, row), hashed) == hashed:
            continue
        changed[table] += 1
        if table in COUNTERS:
            continue
        was_row, now_row = cells_was.get((table, row), {}), cells_now.get((table, row), {})
        fields = sorted(f for f in set(was_row) | set(now_row) if was_row.get(f) != now_row.get(f))
        # A row whose fields cannot be told apart is not known to have changed
        # only where a server writes.
        unexpected = [f for f in fields if f not in MAY_CHANGE.get(table, set())] if fields else ["?"]
        if unexpected:
            wrong[table].append(f"ROW CHANGED: {row}: {', '.join(unexpected)}")
    for table, row in sorted(set(rows_now) - set(rows_was)):
        added[table] += 1
        if table not in MAY_GROW | COUNTERS:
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


def same(first, second):
    held = []
    for prefix in (first, second):
        try:
            rules = read(prefix + ".rules")
        except OSError as error:
            raise SystemExit(f"no definitions to compare: {error}")
        if not rules:
            raise SystemExit(f"no definitions to compare: {prefix}.rules is empty")
        if any(len(rule) != 4 for rule in rules):
            raise SystemExit(f"{prefix}.rules is not a snapshot's: a line without four columns")
        held.append(["\t".join(rule) for rule in rules])
    was, now = (set(lines) for lines in held)
    if was == now:
        print(f"the same {len(was)} definitions, {sum(1 for l in was if l.startswith('version'))} of them schema versions")
        raise SystemExit(0)
    for line in sorted(was - now)[:10]:
        print(f"< {line[:240]}")
    for line in sorted(now - was)[:10]:
        print(f"> {line[:240]}")
    print(f"{len(was ^ now)} lines differ")
    raise SystemExit(1)


def menu():
    import re
    try:
        answer = json.load(sys.stdin)
    except ValueError:
        raise SystemExit("the answer to shell.describe is not JSON")
    if not isinstance(answer, dict) or "nav" not in answer:
        raise SystemExit(f"the answer to shell.describe has no menu: {json.dumps(answer)[:200]}")
    found = set()

    def walk(value):
        if isinstance(value, dict):
            for key, item in value.items():
                if key == "screen" and isinstance(item, str) and re.fullmatch(r"screen:[a-z_]+\.[a-z_]+", item):
                    found.add(item[len("screen:"):])
                walk(item)
        elif isinstance(value, list):
            for item in value:
                walk(item)

    walk(answer["nav"])
    if not found:
        raise SystemExit("the menu offers no screen")
    print("\n".join(sorted(found)))
    raise SystemExit(0)


def baseline(screens, out, tenants):
    broken = False
    lines = [line.split() for line in open(screens) if line.strip()]
    with open(out, "w") as main:
        for tenant in tenants:
            mine = [line for line in lines if line[0] == tenant]
            opened = [line for line in mine if line[2] == "200"]
            for line in opened:
                main.write(f"{tenant} {line[1]}\n")
            for line in mine:
                status = line[2]
                if status == "200":
                    continue
                if not status.isdigit() or not 400 <= int(status) < 500:
                    print(f"SERVER ERROR: {' '.join(line)}")
                    broken = True
                else:
                    print(f"needs a context: {' '.join(line)}")
            if not opened:
                print(f"NO BASELINE: {tenant}: N opened none of the {len(mine)} screens its menu offered")
                broken = True
            else:
                print(f"{tenant}: {len(opened)} main screens of {len(mine)}")
    raise SystemExit(1 if broken else 0)


class Decimal(str):
    """A JSON number with a fraction or an exponent, kept as the text the
    database wrote. Read as a Python float, two amounts that differ past the
    17th digit were one number, and an amount N-1 rewrote that far down
    hashed the same. Integers are Python's own, exact at any size."""


def load(source):
    return json.load(source, parse_float=Decimal)


def canonical(value):
    """One text for one value: a decimal as the digits it was written with,
    unquoted, so it is neither a float nor the string with those digits; keys
    sorted, so the order of a row's fields does not count."""
    if isinstance(value, Decimal):
        return str.__str__(value)
    if isinstance(value, dict):
        return "{" + ",".join(f"{json.dumps(str(k))}:{canonical(v)}" for k, v in sorted(value.items())) + "}"
    if isinstance(value, list):
        return "[" + ",".join(canonical(v) for v in value) + "]"
    if isinstance(value, (str, int, float, bool)) or value is None:
        return json.dumps(value)
    return json.dumps(str(value))


def hashed(value):
    return hashlib.sha256(canonical(value).encode()).hexdigest()[:16]


# `hash < <json>`: the hash a snapshot gives that value, for the tests.
if len(sys.argv) == 2 and sys.argv[1] == "hash":
    print(hashed(load(sys.stdin)))
    raise SystemExit(0)
if len(sys.argv) == 4 and sys.argv[1] == "compare":
    compare(sys.argv[2], sys.argv[3])
if len(sys.argv) == 4 and sys.argv[1] == "same":
    same(sys.argv[2], sys.argv[3])
if len(sys.argv) == 2 and sys.argv[1] == "menu":
    menu()
if len(sys.argv) >= 5 and sys.argv[1] == "baseline":
    baseline(sys.argv[2], sys.argv[3], sys.argv[4:])
if len(sys.argv) != 7:
    raise SystemExit(__doc__)
http, user, password, namespace, db, out = sys.argv[1:7]


def sql(text):
    request = urllib.request.Request(http + "/sql", data=text.encode(), method="POST", headers={
        "Accept": "application/json", "surreal-ns": namespace, "surreal-db": db,
        "Authorization": "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()})
    answers = load(urllib.request.urlopen(request))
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

with open(out + ".rows", "w") as whole, open(out + ".cells", "w") as each:
    for table in tables:
        rows = sql(f"SELECT * FROM `{table}` WITH NOINDEX;")[0]
        for row in rows:
            whole.write(f"{table}\t{row.get('id')}\t{hashed(row)}\n")
            for field, value in sorted(row.items()):
                each.write(f"{table}\t{row.get('id')}\t{field}\t{hashed(value)}\n")
