#!/usr/bin/env bash
# Signing up for the hosted service, eight people of one company at once,
# over two servers on one real database (spec 084).
#
# The rule: a company domain gets three workspaces by itself. The check counts
# the domain's sign-ups and the write adds one; a read takes part in no
# conflict, so eight at once would each count two and each make the third.
# Guard: the server's one `sign_up_turn` row, written first by every
# reservation inside its own transaction (`xlarge_platform::sign_up::TAKE_TURN`),
# so of two at once one goes again and counts what the other wrote. That the
# guard is what holds it is measured in the platform's
# `eight_sign_ups_for_one_domain_at_once_make_no_more_than_its_three`, with a
# pause inside the transaction; here it is the real path, at the real door, on
# a real database:
#
# - each round, eight people of one company ask for a code one after another,
#   from addresses of their own, and then all eight bring theirs back at once
#   over two servers: the domain has three workspaces, and every answer is a
#   yes or the rule's no.
# - the edge is told yes for the three names made and no for the five not.
STORAGE="${STORAGE:-surrealkv}"
source "$(dirname "$0")/common.sh"
ROUNDS=${ROUNDS:-4}
# Eight from one machine in a second: what is measured here is the rule, not
# the door's limit on one caller. The codes go to the log in a development
# build, which is where this reads them.
export XLARGE_RATE_PER_MINUTE=100000 XLARGE_CODE_TO_LOG=1
FREE="partners,products,uom,tax,currency,sales,stock,purchase,invoice,documents,employees,departments"

# serve_hosted <port> : a hosted server under xl.test that takes sign-ups,
# reading each caller from the header a proxy on this machine writes.
serve_hosted() {
  local port=$1
  XLARGE_WALK_MAIL_DNS=1 "$BIN" --db "$DB" serve --domain xl.test --port "$port" --free-modules "$FREE" \
    --sign-up-terms 2026-10-12 --legal https://legal.test/xl --sign-ups-per-day 1000 \
    --client-address-header X-Forwarded-For --trusted-proxy 127.0.0.1 \
    >"$WORK/serve-$port.log" 2>&1 &
  PIDS+=($!)
  wait_until_serving "$port" "$WORK/serve-$port.log"
}

# post <port> <path> <who> <caller> <json> : the status; the body in $WORK/last-<who>
post() {
  curl -s -m 180 -o "$WORK/last-$3" -w '%{http_code}' -X POST "http://127.0.0.1:$1$2" \
    -H 'host: xl.test' -H 'content-type: application/json' -H "x-forwarded-for: $4" -d "$5"
}

# signed_up <domain> : how many workspaces the platform holds for it
signed_up() {
  printf '%s\n' "RETURN array::len(SELECT VALUE id FROM sign_up WHERE domain = '$1');" |
    "$SURREAL" sql --endpoint "$DB" --user root --pass "$ROOT_PASS" \
      --ns yerly --db platform --json 2>/dev/null |
    python3 -c 'import json,sys
found = json.load(sys.stdin)
while isinstance(found, list): found = found[-1]
print(found)'
}

build
start_database
serve_hosted 18461
serve_hosted 18462

say "$ROUNDS rounds: eight of one company ask for a code, then all eight bring it back at once"
for round in $(seq 1 "$ROUNDS"); do
  domain="round$round.example.com"
  codes=()
  for n in 1 2 3 4 5 6 7 8; do
    port=$((18461 + n % 2))
    status=$(post "$port" /api/v1/sign-up/code "$n" "10.$round.0.$n" \
      "{\"email\":\"person$n@$domain\",\"country\":\"tr\",\"taxNumber\":\"1234567890\",\"company\":\"Round $round\",\"workspace\":\"r$round-w$n\",\"terms\":\"2026-10-12\"}")
    [ "$status" = 200 ] || fail "round $round, person $n was refused a code: $status $(cat "$WORK/last-$n")"
    code=$(perl -pe 's/\e\[[0-9;]*m//g' "$WORK/serve-$port.log" | grep -a 'sign-up' |
      grep -o 'code="\{0,1\}[0-9]\{6\}' | tail -1 | grep -o '[0-9]\{6\}$')
    [ -n "$code" ] || fail "round $round, person $n: no code in the log"
    codes[n]=$code
  done
  pids=()
  for n in 1 2 3 4 5 6 7 8; do
    port=$((18461 + n % 2))
    (post "$port" /api/v1/sign-up "$n" "10.$round.0.$n" \
      "{\"email\":\"person$n@$domain\",\"code\":\"${codes[n]}\"}" >"$WORK/status-$n") &
    pids+=($!)
  done
  for pid in "${pids[@]}"; do wait "$pid"; done
  made=0
  for n in 1 2 3 4 5 6 7 8; do
    status=$(cat "$WORK/status-$n")
    case "$status" in
      200) made=$((made + 1)); edge=200 ;;
      400 | 409)
        grep -q '"sign_up.domain_full"' "$WORK/last-$n" ||
          fail "round $round, person $n was refused with something other than the rule: $(cat "$WORK/last-$n")"
        edge=404 ;;
      *) fail "round $round, person $n was answered $status: $(cat "$WORK/last-$n")" ;;
    esac
    asked=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:18461/edge/ask?domain=r$round-w$n.xl.test")
    [ "$asked" = "$edge" ] || fail "round $round: the edge was told $asked for r$round-w$n, not $edge"
  done
  kept=$(signed_up "$domain")
  [ "$made" = 3 ] && [ "$kept" = 3 ] ||
    fail "round $round: $made workspaces were made and $kept kept for one domain, not 3"
  printf '  round %s: 3 made, 5 told the domain is full\n' "$round"
done

say "PASSED: one company domain never had more than its three"
