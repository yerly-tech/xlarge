#!/usr/bin/env bash
# How heavy is a full workspace? Seed one, then time the things a person waits
# for, and print the numbers.
#
# This asserts almost nothing on purpose. The ceilings are generous and are
# there to catch a collapse, not to grade a machine; the point is the printed
# number, written into spec 003 (a private design note) with the date and the machine when the
# phase closes.
#
# The one it exists for is **availability**. ADR 0014's twelfth idiom puts a
# `math::sum` over the ledger inside every outbound move's own transaction, so
# ledger length is in the hot path of every issue — before costing adds a second
# aggregate (ADR 0019). You cannot page a total, and an index narrows which rows
# are read, not how many must be read to add them up. Nobody had measured it.
source "$(dirname "$0")/common.sh"

PARTNERS=${PARTNERS:-100000}
PRODUCTS=${PRODUCTS:-20000}
MOVES=${MOVES:-200000}
# Generous, and there to catch a collapse rather than to grade a machine.
CEILING_MS=${CEILING_MS:-5000}
# Where the ledger is stopped to time one move against it. The column this
# prints is the point of the whole rehearsal.
STEPS_AT=${STEPS_AT:-10000,50000,100000,200000}

build
start_database
workspace acme
serve acme 18501
TOKEN=$(sign_in 18501)
[ -n "$TOKEN" ] || fail "sign in"

# Seeded in the database rather than through the door: a hundred thousand HTTP
# calls would measure curl. What is timed afterwards is the real door.
say "seeding $PARTNERS partners, $PRODUCTS products and $MOVES moves"
seeded_at=$(date +%s)

# The six places a new workspace is given (`stock::seed`) are already there,
# so they are looked up rather than made: making one again is refused by the
# unique index on the code, and a seed that quietly failed would leave every
# move pointing at a place that does not exist — which is how this rehearsal
# came to report an empty warehouse after the defaults were seeded.
# A product is counted in something, and `record::exists` means the unit has to
# be a row that is already there. `uom` seeds its nine when the workspace is
# made, so this looks the one it wants up rather than making a tenth — which the
# unique index on the code would refuse anyway.
id_of() {
  sql "$1" | python3 -c '
import json, sys
found = json.load(sys.stdin)
while isinstance(found, list) and found:
    found = found[0]
print(found if isinstance(found, str) else "")'
}
KG=$(id_of "SELECT VALUE record::id(id) FROM uom WHERE code = 'KG' LIMIT 1;")
[ -n "$KG" ] || fail "the workspace has no units; was uom seeded?"
STOCK=$(id_of "SELECT VALUE record::id(id) FROM stock_location WHERE code = 'STOCK' LIMIT 1;")
SUPPLIER=$(id_of "SELECT VALUE record::id(id) FROM stock_location WHERE code = 'SUPPLIER' LIMIT 1;")
[ -n "$STOCK" ] && [ -n "$SUPPLIER" ] ||
  fail "the workspace has no default places; was stock seeded?"

# `INSERT` with a generated array, in batches, so one statement does not carry a
# hundred thousand objects. The array goes straight into `INSERT`: a `LET` does
# not survive to the next statement in `surreal sql`, and the INSERT then reads
# NONE and says so in a way that is easy to read as "nothing to insert".
batch() {
  local table=$1 from=$2 to=$3 body=$4
  sql "INSERT INTO $table array::map(array::range($from, $to), |\$n| $body);" >/dev/null
}
step() { echo $(( $2 > $3 ? $3 : $2 )); }
for start in $(seq 0 10000 $((PARTNERS - 1))); do
  batch partner "$start" "$(step "" $((start + 10000)) "$PARTNERS")" \
    "{ code: 'P' + <string>\$n, name: 'Partner ' + <string>\$n, kind: 'customer', archived: false, version: 1 }"
done
for start in $(seq 0 10000 $((PRODUCTS - 1))); do
  batch product "$start" "$(step "" $((start + 10000)) "$PRODUCTS")" \
    "{ sku: 'SKU-' + <string>\$n, name: 'Product ' + <string>\$n, unit: type::record('uom', '$KG'), archived: false, version: 1, stock_lot_tracked: false }"
done

# Every move on **one** product, because that is the question: what an
# availability check costs when one thing has a long history. A ledger spread
# thinly over twenty thousand products would measure the index instead.
HOT=$(id_of "SELECT VALUE record::id(id) FROM product WHERE sku = 'SKU-0' ORDER BY id LIMIT 1;")
[ -n "$HOT" ] || fail "the seeded products are not there"
WHO=$(id_of "SELECT VALUE record::id(id) FROM app_user ORDER BY id LIMIT 1;")
[ -n "$WHO" ] || fail "the workspace has nobody in it"

# **The guard is taken off for the seed, and put back before anything is
# timed.**
#
# Not for speed alone. The guard sums the whole ledger for one product, lot and
# place on every insert, so seeding N moves through it is N sums over an average
# of N/2 rows — quadratic, and measured: with the guard on, a batch of ten
# thousand rows on top of twenty thousand had not finished in forty seconds and
# was getting slower. That number is a finding about **bulk loading**, and it is
# written into spec 003; it is not what a person waits for, because a
# person makes one move at a time. What a person waits for is timed below, with
# the guard back on, one move at a time, at each ledger length.
# The guard's own definition, as the database holds it. Kept and put back
# verbatim: `xlarge-server admin schema apply` is idempotent by version and applies
# nothing to a workspace already at the current one, so it cannot restore
# something removed underneath it.
GUARD=$(sql "INFO FOR TABLE stock_move;" | python3 -c '
import json, sys
found = json.load(sys.stdin)
while isinstance(found, list) and found:
    found = found[0]
print((found.get("events") or {}).get("stock_move_guard", "") if isinstance(found, dict) else "")')
[ -n "$GUARD" ] || fail "the guard is not on the table to begin with"

seed_moves() {
  local upto=$1 from=$2 start
  sql "REMOVE EVENT stock_move_guard ON TABLE stock_move;" >/dev/null
  for start in $(seq "$from" 10000 $((upto - 1))); do
    batch stock_move "$start" "$(step "" $((start + 10000)) "$upto")" \
      "{ product: type::record('product', '$HOT'), location: type::record('stock_location', '$STOCK'), qty: 1dec, reason: 'receipt', at: time::now(), by: type::record('app_user', '$WHO') }"
  done
  sql "$GUARD;" >/dev/null
  local guarded
  guarded=$(sql "INFO FOR TABLE stock_move;" | grep -c stock_move_guard || true)
  [ "$guarded" -ge 1 ] || fail "the guard did not come back; every number below would be a lie"
}
echo "seeded in $(( $(date +%s) - seeded_at ))s"

counted() { sql "SELECT count() AS n FROM $1 GROUP ALL;" | one_number n; }
echo "partners: $(counted partner)  products: $(counted product)  moves: $(counted stock_move)"

# How long one call takes, in milliseconds, read off the wall clock around it.
timed() {
  local what=$1
  shift
  local started
  started=$(python3 -c 'import time; print(int(time.time()*1000))')
  "$@" >"$WORK/timed" 2>&1
  local took=$(( $(python3 -c 'import time; print(int(time.time()*1000))') - started ))
  printf '%-34s %6d ms\n' "$what" "$took"
  echo "$took" >>"$WORK/times"
  [ "$took" -le "$CEILING_MS" ] ||
    fail "$what took ${took}ms, past the ${CEILING_MS}ms ceiling — see the printed numbers above"
}

page_of() { call 18501 "$TOKEN" "$1" "$2"; }
# The cursor the last page ended on, out of whatever the last call answered.
cursor_in() {
  head -1 "$1" | python3 -c '
import json, sys
try:
    print(json.load(sys.stdin).get("nextCursor") or "")
except Exception:
    print("")'
}

say "what a person waits for"
timed "partners, first page" page_of partners.list '{"limit":50}'
CURSOR=$(cursor_in "$WORK/timed")
[ -n "$CURSOR" ] || fail "the first page carried no cursor, so there is no tenth page to time"
for _ in $(seq 1 8); do
  page_of partners.list "{\"limit\":50,\"cursor\":\"$CURSOR\"}" >"$WORK/page"
  CURSOR=$(cursor_in "$WORK/page")
  [ -n "$CURSOR" ] || fail "the list ran out before the tenth page"
done
timed "partners, tenth page" page_of partners.list "{\"limit\":50,\"cursor\":\"$CURSOR\"}"
# A key-based cursor answers the same question wherever it is asked, and this is
# the number that says so: a tenth page much slower than a first is an offset
# pretending to be a cursor.
timed "products, first page" page_of products.list '{"limit":50}'
timed "the ledger, first page" page_of stock.moves '{"limit":50}'

say "what one move costs as the ledger grows"
# The question ADR 0019 asks and nobody had answered. Availability is a
# `math::sum` over the ledger **inside every outbound move's own transaction**
# (ADR 0014, idiom 12), so the length of the ledger is in the hot path of every
# issue — before costing adds a second aggregate. You cannot page a total, and
# an index narrows which rows are read, not how many must be read to add them
# up.
#
# One move at a time, through the real door, at each length. The shape of the
# column below is the finding: flat means the sum is not the cost, and a
# straight line means every issue this workspace ever makes gets slower for as
# long as it keeps records.
printf '%10s  %s\n' "ledger" "one issue, guard and all"
at=0
for mark in $(printf '%s\n' $STEPS_AT | tr ',' ' '); do
  [ "$mark" -gt "$MOVES" ] && break
  seed_moves "$mark" "$at"
  at=$mark
  started=$(python3 -c 'import time; print(int(time.time()*1000))')
  page_of stock.issue '{"sku":"SKU-0","from":"STOCK","to":"SUPPLIER","qty":"1"}' >"$WORK/timed"
  took=$(( $(python3 -c 'import time; print(int(time.time()*1000))') - started ))
  [ "$(tail -1 "$WORK/timed")" = 200 ] || fail "the issue was refused: $(head -1 "$WORK/timed")"
  printf '%10s  %6d ms\n' "$mark" "$took"
  echo "$took" >>"$WORK/curve"
  [ "$took" -le "$CEILING_MS" ] ||
    fail "one issue against $mark rows took ${took}ms, past the ${CEILING_MS}ms ceiling"
done

say "and the reads beside it"
timed "what is on hand" page_of stock.on_hand '{}'
timed "what it has cost" page_of stock.cost '{"sku":"SKU-0"}'

say "an import of a thousand rows, by hand and from a file"
# By hand first, as the number the file is compared against.
started=$(python3 -c 'import time; print(int(time.time()*1000))')
for n in $(seq 1 1000); do
  action 18501 "$TOKEN" partners.create "{\"name\":\"Imported $n\"}" >/dev/null
done
printf '%-34s %6d ms\n' "1,000 partners, one at a time" \
  "$(( $(python3 -c 'import time; print(int(time.time()*1000))') - started ))"

# And from a file, through the door a person uses: upload, check, then commit
# in steps until nothing is waiting. This is the load spec 003 names — 1,000
# partners, 1,000 products and 200 employees — at its full size, which the
# server's own test runs at a tenth in a debug build.
#
# The check is timed apart from the commit on purpose: the check reads and
# refuses the whole file in one call, and it is the one a person sits in front
# of before deciding to go on.
upload() { # upload <name> <file> → attachment id
  curl -s -X POST "http://127.0.0.1:18501/api/v1/files" \
    -H "authorization: Bearer $TOKEN" -H 'content-type: text/csv' \
    -H "x-file-name: $1" --data-binary "@$2" | field id
}

loaded() { # loaded <name> <action> <file> <rows>
  local name=$1 what=$2 file=$3 rows=$4 id waiting done_ failed started took
  id=$(upload "$name" "$file")
  [ -n "$id" ] || fail "$name was not uploaded"
  started=$(python3 -c 'import time; print(int(time.time()*1000))')
  call 18501 "$TOKEN" imports.start "{\"file\":\"$id\",\"action\":\"$what\"}" >"$WORK/import"
  [ "$(tail -1 "$WORK/import")" = 200 ] || fail "the check refused $name: $(head -1 "$WORK/import")"
  took=$(( $(python3 -c 'import time; print(int(time.time()*1000))') - started ))
  printf '%-34s %6d ms\n' "$rows rows, checked" "$took"
  local job
  job=$(head -1 "$WORK/import" | field id)
  started=$(python3 -c 'import time; print(int(time.time()*1000))')
  waiting=1
  while [ "$waiting" != 0 ]; do
    call 18501 "$TOKEN" imports.commit "{\"id\":\"$job\",\"limit\":500}" >"$WORK/import"
    [ "$(tail -1 "$WORK/import")" = 200 ] || fail "a step of $name failed: $(head -1 "$WORK/import")"
    waiting=$(head -1 "$WORK/import" | field waiting)
    [ -n "$waiting" ] || fail "a step of $name answered no count"
  done
  took=$(( $(python3 -c 'import time; print(int(time.time()*1000))') - started ))
  done_=$(head -1 "$WORK/import" | field done)
  failed=$(head -1 "$WORK/import" | field failed)
  printf '%-34s %6d ms  (%s in, %s refused)\n' "$rows rows, loaded from the file" "$took" "$done_" "$failed"
  [ "$done_" = "$rows" ] || fail "$name: $done_ of $rows rows went in, $failed refused"
  # The file is not kept: an employee file carries phone numbers.
  sql "SELECT VALUE file FROM type::record('import_job', '$job');" | grep -q attachment &&
    fail "$name: the job kept its file"
  return 0
}

# Three files, as a person's spreadsheet saves them: the employees' one with
# semicolons and Turkish days, which is what Excel writes here.
python3 - "$WORK" <<'SHEETS'
import sys

work = sys.argv[1]
with open(f"{work}/partners.csv", "w") as f:
    f.write("code,name,kind\n")
    for n in range(1, 1001):
        f.write(f"FILE-{n:04},From a file {n},customer\n")
with open(f"{work}/products.csv", "w") as f:
    f.write("sku,name,unit\n")
    for n in range(1, 1001):
        f.write(f"FSKU-{n:04},Filed product {n},KG\n")
with open(f"{work}/employees.csv", "w") as f:
    f.write("name;phone;hired_at\n")
    for n in range(1, 201):
        f.write(f"Filed employee {n};0532 000 {n:04};15.01.2026\n")
SHEETS

loaded partners.csv partners.create "$WORK/partners.csv" 1000
loaded products.csv products.create "$WORK/products.csv" 1000
loaded employees.csv employees.create "$WORK/employees.csv" 200

say "passed — the numbers above are the point"
