#!/usr/bin/env bash
# How long the palette's record search takes at 1k and 100k rows of each table
# (spec 165), and whether a word that matches nothing still reads the table.
#
# The same shape as the cache review: release, surrealkv, one workspace, a
# database of its own, twenty warm repeats, nearest-rank percentiles. The
# numbers go beside the private measurement record `cache-2026-10-31-mac.json`.
#
#   scripts/rehearse/search-scan.sh
#   just rehearse search-scan          # through the pinned SurrealDB
#
# It seeds partners, products, samples and invoices with the names the spec
# names: `Partner N`, `Product N`, `S-000418`, `SKU-418`, and an invoice for
# each partner. Then it asks `shell.search` and the four lists, and prints the
# p50 and p95 of twenty warm calls. Nothing is asserted: the number is the
# point, and the spec says which one is too slow.
source "$(dirname "$0")/common.sh"

STORAGE=surrealkv
PROFILE=release
BIN="$TARGET/release/xlarge-server"
# The measurement makes more calls a minute than the door's default allows.
export XLARGE_RATE_PER_MINUTE=100000
export STORAGE PROFILE BIN
# The rows of each table, in one workspace, at each size the spec asks for.
SIZES="${1:-${SIZES:-1000 100000}}"
WARM="${WARM:-20}"
# The door allows thirty costly asks a minute; one measurement is twenty-three.
# A pause between them keeps the number about the query rather than a refusal.
PACING="${PACING:-50}"

say "search at 1k and 100k rows (spec 165)"

# A laboratory workspace: its kind grants the laboratory modules, and the four
# tables of the palette measurement are among them. The laboratory kind and
# modules live in xlarge-lims (spec 207); the community core carries neither.
VERTICAL="${VERTICAL:-laboratory}"
if [ ! -d "$ROOT/src/modules/lab_samples" ]; then
  fail "search-scan measures the laboratory (spec 165): run it in xlarge-lims, which carries the laboratory kind and modules (spec 207)"
fi

build
start_database

workspace_lab() {
  local tenant=$1
  xl admin tenant create --tenant "$tenant" --name "$tenant" \
    --owner owner@example.com --vertical "$VERTICAL" >/dev/null ||
    fail "tenant create"
  xl admin user password --tenant "$tenant" --email owner@example.com \
    --password "a long enough password" >/dev/null ||
    fail "user password"
}

# One batch of 10,000 rows, so one statement does not carry a hundred thousand
# objects. The array goes straight into INSERT; a LET does not survive to the
# next statement in `surreal sql`.
batch() {
  local tenant=$1 table=$2 from=$3 to=$4 body=$5
  sql "INSERT INTO $table array::map(array::range($from, $to), |\$n| $body);" "$tenant" >/dev/null ||
    fail "seeding $table from $from"
}
step() { echo $(( $2 > $3 ? $3 : $2 )); }

# The first value a `SELECT VALUE` answered, or empty. `one_number` reads a
# field of an object and would call a bare string unreadable.
one_value() {
  python3 -c '
import json, sys
found = json.load(sys.stdin)
while isinstance(found, list):
    if not found:
        print("")
        raise SystemExit
    found = found[0]
print(found if isinstance(found, str) else "")'
}

seed() {
  local tenant=$1 rows=$2
  local start kg who partner
  kg=$(sql "SELECT VALUE record::id(id) FROM uom WHERE code = 'KG' LIMIT 1;" "$tenant" | one_value)
  [ -n "$kg" ] && [ "$kg" != "UNREADABLE" ] || fail "the workspace has no KG unit"
  who=$(sql "SELECT VALUE record::id(id) FROM app_user ORDER BY id LIMIT 1;" "$tenant" | one_value)
  [ -n "$who" ] && [ "$who" != "UNREADABLE" ] || fail "the workspace has nobody in it"

  say "seeding $rows partners"
  for start in $(seq 0 10000 $((rows - 1))); do
    batch "$tenant" partner "$start" "$(step "" $((start + 10000)) "$rows")" \
      "{ code: 'P' + <string> \$n, name: 'Partner ' + <string> \$n, kind: 'customer', archived: false, version: 1 }"
  done
  say "seeding $rows products"
  for start in $(seq 0 10000 $((rows - 1))); do
    batch "$tenant" product "$start" "$(step "" $((start + 10000)) "$rows")" \
      "{ sku: 'SKU-' + <string> \$n, name: 'Product ' + <string> \$n, unit: type::record('uom', '$kg'), archived: false, version: 1, stock_lot_tracked: false }"
  done
  say "seeding $rows samples"
  for start in $(seq 0 10000 $((rows - 1))); do
    batch "$tenant" sample "$start" "$(step "" $((start + 10000)) "$rows")" \
      "{ code: 'S-' + string::repeat('0', 6 - string::len(<string> \$n)) + <string> \$n, description: 'Sample ' + <string> \$n, source: 'customer', sampled_by: 'customer', state: 'received', version: 1 }"
  done
  partner=$(sql "SELECT VALUE record::id(id) FROM partner ORDER BY id LIMIT 1;" "$tenant" | one_value)
  [ -n "$partner" ] && [ "$partner" != "UNREADABLE" ] || fail "the seeded partners are not there"
  say "seeding $rows invoices"
  for start in $(seq 0 10000 $((rows - 1))); do
    batch "$tenant" invoice "$start" "$(step "" $((start + 10000)) "$rows")" \
      "{ partner: type::record('partner', '$partner'), currency: 'TRY', base_currency: 'TRY', written_on: '2026-01-01', due_on: '2026-02-01', customer_name: 'Partner ' + <string> \$n, created_by: type::record('app_user', '$who') }"
  done
  say "seeded"
}

# A full-text index compacts what the seed wrote in the background. A query
# that arrives while a hundred thousand terms are still pending reads both
# halves and can pass the door's thirty seconds; the number wanted is the warm
# one, after the index is ready. Waits for each searched index, two minutes at
# most, and says which one if it never is.
wait_for_indexes() {
  local tenant=$1 spec table index state out
  for spec in \
    "partner partner_name_search" "partner partner_code_search" \
    "product product_name_search" "product product_sku_search" \
    "sample sample_code_search" "sample sample_description_search" \
    "invoice invoice_number_search" "invoice invoice_customer_search"; do
    set -- $spec
    table=$1
    index=$2
    state=""
    for _ in $(seq 1 120); do
      out=$(sql "INFO FOR INDEX $index ON $table;" "$tenant")
      if printf '%s' "$out" | grep -q '"compacting":false' &&
        printf '%s' "$out" | grep -q '"pending":0' &&
        printf '%s' "$out" | grep -q '"status":"ready"'; then
        state="ready"
        break
      fi
      sleep 2
    done
    [ "$state" = ready ] || fail "$index on $table did not settle: $out"
  done
  say "indexes ready"
}

# One label, one action, one context: warm, then twenty calls, p50 and p95.
# The milliseconds are the whole HTTP request, as the cache review's `curl`
# column is; the same harness before the index measured the palette there.
measure() {
  local port=$1 token=$2 label=$3 action=$4 context=$5
  local i started took
  for i in 1 2 3; do call "$port" "$token" "$action" "$context" >/dev/null; done
  : >"$WORK/times"
  for i in $(seq 1 "$WARM"); do
    started=$(python3 -c 'import time; print(int(time.time()*1000))')
    call "$port" "$token" "$action" "$context" >"$WORK/answer"
    took=$(( $(python3 -c 'import time; print(int(time.time()*1000))') - started ))
    [ "$(tail -1 "$WORK/answer")" = 200 ] || fail "$label was refused: $(head -1 "$WORK/answer")"
    echo "$took" >>"$WORK/times"
  done
  python3 - "$label" "$WARM" "$WORK/times" <<'PY'
import sys
label, n, path = sys.argv[1], int(sys.argv[2]), sys.argv[3]
times = sorted(int(line) for line in open(path) if line.strip())
def pct(p):
    return times[max(0, min(len(times) - 1, (p * len(times) + 99) // 100 - 1))]
print(f"{label:28} p50 {pct(50):5} ms   p95 {pct(95):5} ms")
PY
  sleep "$PACING"
}

for rows in $SIZES; do
  tenant="search$rows"
  port=$((18500 + rows / 1000))
  workspace_lab "$tenant"
  serve "$tenant" "$port"
  token=$(sign_in "$port")
  [ -n "$token" ] || fail "sign in on $tenant"
  say "$tenant: $rows rows of each table"
  seed "$tenant" "$rows"
  wait_for_indexes "$tenant"
  say "store $(du -sh "$WORK/db" | cut -f1)"
  measure "$port" "$token" "partners list 418" partners.list '{"query":"Partner 418","limit":50}'
  measure "$port" "$token" "products list 418" products.list '{"query":"SKU-418","limit":50}'
  measure "$port" "$token" "samples list 418" lab_samples.list '{"query":"S-000418","limit":50}'
  measure "$port" "$token" "invoices list 418" invoice.invoices '{"query":"Partner 418","limit":50}'
  measure "$port" "$token" "partners list Partner" partners.list '{"query":"Partner","limit":50}'
  measure "$port" "$token" "invoices list Partner" invoice.invoices '{"query":"Partner","limit":50}'
  measure "$port" "$token" "palette Partner 418" shell.search '{"query":"Partner 418"}'
  measure "$port" "$token" "palette S-000418" shell.search '{"query":"S-000418"}'
  measure "$port" "$token" "palette SKU-418" shell.search '{"query":"SKU-418"}'
  measure "$port" "$token" "palette Partner" shell.search '{"query":"Partner"}'
done

say "done"
