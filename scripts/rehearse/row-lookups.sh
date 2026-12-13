#!/usr/bin/env bash
# How a list's lookups for each row grow with the table they look in, and what
# the indexes spec 138 adds cost a large workspace at boot.
#
# Three real lists, through the door: a person's support conversations (each
# asks for its last message), the expense claims (each adds up its lines) and
# the ledger (each entry asks which entry reverses it). For the first two the
# rows a list shows, and the table they are listed from, are held still; only
# the table they look in grows, from SMALL rows to ten times as many. A lookup
# that reads the index takes about the same time at both sizes. One that reads
# the whole table for every row, as `$parent.<field>` did on SurrealDB 3.3.4,
# takes about ten times as long at the larger.
#
# The ledger looks in the table it lists, so it cannot be held still: its page
# is timed as well with no lookup, with the block spec 138 writes, and with the
# `$parent` it replaced, over the same rows.
#
# Last, the workspace grows to BOOT_ROWS entries and as many mails, and boots
# twice: once with nothing to apply, and once as the first boot of this build
# does on a workspace made before it, where the two files spec 138 changed are
# applied again and its two indexes are built over every row.
#
#   just rehearse row-lookups
#   STORAGE=surrealkv just rehearse row-lookups     # the engine a box runs
#
# Not in `all`: it seeds a large workspace, and its numbers go into spec 138's
# As built. It asserts only a collapse.
source "$(dirname "$0")/common.sh"
SMALL=${SMALL:-2000}
# A hundred thousand entries, two lines each: the two hundred thousand ledger
# lines how-heavy seeds.
BOOT_ROWS=${BOOT_ROWS:-100000}
# Ten times the rows under this many times the time, or a lookup reads the
# table: a generous line, there to catch a collapse.
CEILING=${CEILING:-3}
PORT=18521
build
start_database
workspace acme
# Support is YerlyBot's (spec 036), answered only with the helper on and the
# company door open, which wants a key's digest and a console; nothing here
# calls either. Without a meaning model the helper searches the help by its
# words, and boots at once.
printf '%064d\n' 0 >"$WORK/company-key"
export XLARGE_HELPER=on XLARGE_COMPANY_PORT=18522 XLARGE_COMPANY_KEY_FILE="$WORK/company-key" \
  XLARGE_COMPANY_CONSOLE=127.0.0.1
serve acme "$PORT"
TOKEN=$(sign_in "$PORT")
[ -n "$TOKEN" ] || fail "sign in"

ME=$(sql "SELECT VALUE record::id(id) FROM app_user WHERE email = 'owner@example.com';" |
  python3 -c 'import json,sys; v=json.load(sys.stdin)
while isinstance(v, list): v = v[0]
print(v)')
[ -n "$ME" ] || fail "no owner"

say "the rows the lists show: 100 conversations of 5 messages, 50 claims of 5 lines, 50 entries"
sql "CREATE account:rl1 SET code = '999.RL1', name = 'Rehearsal one', kind = 'asset';
     CREATE account:rl2 SET code = '999.RL2', name = 'Rehearsal two', kind = 'income';
     CREATE expense_category:rl SET name = 'Rehearsal';" >/dev/null
# The rows no list shows, and that hold what grows: a hundred old conversations
# and a hundred claims with lower ids than the page.
sql "FOR \$n IN 1..=100 {
       CREATE type::record('support_thread', 'a' + <string> (1000 + \$n))
         SET author = type::record('app_user', '$ME'), state = 'open', updated_at = time::now() - 1d;
       CREATE type::record('expense_claim', 'a' + <string> (1000 + \$n))
         SET code = 'RL-A' + <string> \$n, person = type::record('app_user', '$ME'),
             title = 'filler', period = '2026-10', currency = 'TRY';
     };" >/dev/null || fail "seeding the hidden rows"
sql "FOR \$n IN 1..=50 {
       CREATE type::record('journal_entry', 'z' + <string> (1000 + \$n))
         SET number = 'RL-Z' + <string> \$n, day = '2026-10-01', period = '2026-10',
             description = 'shown', source = 'manual', created_by = '$ME',
             lines = [{ account: account:rl1, debit: 1dec, credit: 0dec },
                      { account: account:rl2, debit: 0dec, credit: 1dec }];
       CREATE type::record('expense_claim', 'z' + <string> (1000 + \$n))
         SET code = 'RL-Z' + <string> \$n, person = type::record('app_user', '$ME'),
             title = 'shown', period = '2026-10', currency = 'TRY';
       FOR \$l IN 1..=5 {
         CREATE expense_line SET claim = type::record('expense_claim', 'z' + <string> (1000 + \$n)),
           day = '2026-10-01', category = expense_category:rl, gross = 10dec, net = 10dec;
       };
     };
     FOR \$n IN 1..=100 {
       CREATE type::record('support_thread', 'z' + <string> (1000 + \$n))
         SET author = type::record('app_user', '$ME'), state = 'open', updated_at = time::now();
       FOR \$m IN 1..=5 {
         CREATE support_message SET thread = type::record('support_thread', 'z' + <string> (1000 + \$n)),
           side = 'person', by = '$ME', text = 'shown';
       };
     };" >/dev/null || fail "seeding the shown rows"

# entries <first> <last>: journal entries first..last, below the page.
entries() {
  sql "FOR \$n IN $1..=$2 {
         CREATE type::record('journal_entry', 'a' + <string> (10000000 + \$n))
           SET number = 'RL-' + <string> \$n, day = '2026-10-01', period = '2026-10',
               description = 'filler', source = 'manual', created_by = '$ME',
               lines = [{ account: account:rl1, debit: 1dec, credit: 0dec },
                        { account: account:rl2, debit: 0dec, credit: 1dec }];
       };" >/dev/null || fail "seeding entries"
}
# add <first> <last>: rows first..last of each looked-up table, on rows no list
# shows: messages on the old conversations, lines on the hidden claims, entries.
add() {
  entries "$1" "$2"
  sql "FOR \$n IN $1..=$2 {
         CREATE support_message SET
           thread = type::record('support_thread', 'a' + <string> (1001 + \$n % 100)),
           side = 'person', by = '$ME', text = 'filler';
         CREATE expense_line SET
           claim = type::record('expense_claim', 'a' + <string> (1001 + \$n % 100)),
           day = '2026-10-01', category = expense_category:rl, gross = 10dec, net = 10dec;
       };" >/dev/null || fail "seeding messages and lines"
}

# How many rows each looked-up table holds: a seed that failed statement by
# statement still exits 0, and would leave the lists measured over nothing.
holds() { # holds <rows each table must hold beyond the shown ones>
  local entries messages lines
  entries=$(sql "SELECT count() FROM journal_entry WHERE description = 'filler' GROUP ALL;" | one_number count)
  messages=$(sql "SELECT count() FROM support_message WHERE text = 'filler' GROUP ALL;" | one_number count)
  lines=$(sql "SELECT count() FROM expense_line WHERE claim.title = 'filler' GROUP ALL;" | one_number count)
  [ "$entries/$messages/$lines" = "$1/$1/$1" ] ||
    fail "the tables hold $entries entries, $messages messages and $lines lines, not $1 each"
}

ms() { python3 -c 'import sys; print(round(float(sys.stdin.read()) * 1000))'; }

# The best of five calls of one list, in milliseconds, after one to warm it.
best_ms() {
  local best=999999 ms
  call "$PORT" "$TOKEN" "$1" "$2" >"$WORK/answer.json"
  tail -1 "$WORK/answer.json" | grep -q '^200$' || fail "$1 answered $(tail -c 300 "$WORK/answer.json")"
  for _ in 1 2 3 4 5; do
    ms=$(curl -s -o /dev/null -w '%{time_total}' -X POST "http://127.0.0.1:$PORT/api/v1/action" \
      -H 'content-type: application/json' -H "authorization: Bearer $TOKEN" \
      -d "{\"surfaceId\":\"\",\"action\":\"$1\",\"context\":$2}" | ms)
    [ "$ms" -lt "$best" ] && best=$ms
  done
  echo "$best"
}

# The best of five runs of one statement on the workspace's database.
best_sql_ms() {
  local best=999999 ms
  for _ in 1 2 3 4 5; do
    ms=$(curl -s -o "$WORK/sql.json" -w '%{time_total}' -u "root:$ROOT_PASS" \
      -H 'surreal-ns: yerly' -H 'surreal-db: t_acme' -H 'Accept: application/json' \
      -X POST --data-binary "$1" "http://127.0.0.1:$DB_PORT/sql" | ms)
    grep -q '"status":"OK"' "$WORK/sql.json" || fail "the ledger's page: $(head -c 300 "$WORK/sql.json")"
    [ "$ms" -lt "$best" ] && best=$ms
  done
  echo "$best"
}

PAGE='SELECT number, day, description FROM journal_entry ORDER BY id DESC LIMIT 50;'
BLOCK='SELECT number, day, description, { LET $entry = $this.id;
         (SELECT VALUE number FROM journal_entry WHERE reverses = $entry ORDER BY id LIMIT 1)[0] } AS reversed_by
       FROM journal_entry ORDER BY id DESC LIMIT 50;'
PARENT='SELECT number, day, description,
         (SELECT VALUE number FROM journal_entry WHERE reverses = $parent.id ORDER BY id LIMIT 1)[0] AS reversed_by
       FROM journal_entry ORDER BY id DESC LIMIT 50;'

measure() { # measure <slot> <rows>
  # A refusal inside `$(…)` ends only that subshell: said again here.
  SUPPORT[$1]=$(best_ms support.threads '{}') || exit 1
  CLAIMS[$1]=$(best_ms expense.list '{}') || exit 1
  LEDGER[$1]=$(best_ms accounting.entries '{}') || exit 1
  ALONE[$1]=$(best_sql_ms "$PAGE") || exit 1
  WITH_BLOCK[$1]=$(best_sql_ms "$BLOCK") || exit 1
  WITH_PARENT[$1]=$(best_sql_ms "$PARENT") || exit 1
  printf '  %7s rows: support %4s ms · claims %4s ms · ledger %4s ms (its page alone %s, with the block %s, with $parent %s)\n' \
    "$2" "${SUPPORT[$1]}" "${CLAIMS[$1]}" "${LEDGER[$1]}" "${ALONE[$1]}" "${WITH_BLOCK[$1]}" "${WITH_PARENT[$1]}"
}

say "the tables looked in at $SMALL rows, then at $((SMALL * 10))"
add 1 "$SMALL"
holds "$SMALL"
measure 0 "$SMALL"
add $((SMALL + 1)) $((SMALL * 10))
holds $((SMALL * 10))
measure 1 $((SMALL * 10))

for list in SUPPORT CLAIMS; do
  eval "small=\${$list[0]} large=\${$list[1]}"
  [ "$large" -le $((small * CEILING + 5)) ] ||
    fail "$list: ${small} ms at $SMALL rows and ${large} ms at ten times as many; its lookups read the table"
done
[ "${WITH_BLOCK[1]}" -le $((ALONE[1] * CEILING + 5)) ] ||
  fail "the ledger's page takes ${ALONE[1]} ms alone and ${WITH_BLOCK[1]} ms with its lookup; the lookup reads the table"

stop_last() {
  local pid="${PIDS[${#PIDS[@]}-1]}"
  kill "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
  unset 'PIDS[${#PIDS[@]}-1]'
}

# boot <port>: from starting the server to its first page of the ledger, in
# BOOT_MS. Not in a `$(…)`: the server it starts belongs to this shell's PIDS.
boot() {
  local started token
  started=$(python3 -c 'import time; print(time.time())')
  serve acme "$1"
  token=$(sign_in "$1")
  call "$1" "$token" accounting.entries '{}' | tail -1 | grep -q '^200$' || fail "the ledger after a boot"
  BOOT_MS=$(python3 -c "import time; print(round((time.time() - $started) * 1000))")
}

say "at boot, over $BOOT_ROWS entries and as many mails"
# Ten thousand a statement: one FOR over a hundred thousand is one transaction,
# and the memory engine was still writing it after an hour (2026-10-15).
for ((from = SMALL * 10 + 1; from <= BOOT_ROWS; from += 10000)); do
  entries "$from" $((from + 9999 < BOOT_ROWS ? from + 9999 : BOOT_ROWS))
done
for ((from = 1; from <= BOOT_ROWS; from += 10000)); do
  sql "FOR \$n IN $from..=$((from + 9999 < BOOT_ROWS ? from + 9999 : BOOT_ROWS)) {
         CREATE mail SET kind = 'rehearsal', about = 'report_run:' + <string> \$n,
           once = crypto::sha256(<string> \$n), subject = 'filler', body = 'filler', state = 'sent';
       };" >/dev/null || fail "seeding mails"
done
mails=$(sql "SELECT count() FROM mail WHERE kind = 'rehearsal' GROUP ALL;" | one_number count)
entries=$(sql "SELECT count() FROM journal_entry GROUP ALL;" | one_number count)
[ "$mails" = "$BOOT_ROWS" ] && [ "$entries" -ge "$BOOT_ROWS" ] ||
  fail "the workspace holds $entries entries and $mails mails, not $BOOT_ROWS of each"

stop_last
boot 18523
plain=$BOOT_MS
stop_last
# Both files spec 138 changed applied again, their indexes all there: what any
# change to these two files costs a large workspace at its next boot, since
# every definition in them is sent again.
sql "UPDATE _schema_version:identity, _schema_version:accounting SET fingerprint = 'before spec 138';" \
  >/dev/null || fail "marking the files unapplied"
boot 18524
reapplied=$BOOT_MS
stop_last
# And a workspace made before spec 138: neither of its indexes either.
sql "REMOVE INDEX journal_entry_reverses ON journal_entry;
     REMOVE INDEX mail_about ON mail;
     UPDATE _schema_version:identity, _schema_version:accounting SET fingerprint = 'before spec 138';" \
  >/dev/null || fail "taking the indexes away"
boot 18525
rebuilt=$BOOT_MS
for port in 18524 18525; do
  grep 'schema applied' "$WORK/serve-$port.log" | grep -q 'accounting' ||
    fail "the boot on $port did not apply accounting's schema again: $(grep -i 'schema' "$WORK/serve-$port.log" | tail -3)"
done
for index in "journal_entry journal_entry_reverses" "mail mail_about"; do
  set -- $index
  sql "INFO FOR TABLE $1;" | grep -q "\"$2\"" || fail "$2 is not there after the boot"
done
printf '  a boot with nothing to apply: %s ms\n' "$plain"
printf '  both files applied again, every index in them sent again: %s ms\n' "$reapplied"
printf '  the same, and the two indexes built from nothing: %s ms\n' "$rebuilt"
say "passed"
