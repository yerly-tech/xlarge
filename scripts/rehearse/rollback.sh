#!/usr/bin/env bash
# Going back one build: blue-green deployment, phase 1. A deploy that has to be
# undone starts the build before it on the database the newer one already
# brought forward. This rehearses exactly that and says what it costs.
#
#   1. two builds: the previous one (N-1) and this checkout (N);
#   2. N on a throwaway database, on disk: two workspaces with a day's rows in
#      them (the general demo and the manufacturing one), the main screens opened;
#   3. N stopped, and what the database holds written down: every definition
#      (tables, fields, events, indexes, functions, schema versions) and every
#      row, by id and content;
#   4. N-1 started on the same database: it boots, the owners sign in, and the
#      main screens N opened answer; stopped, and compared with step 3 - every
#      row, every schema version and every guard (events, ASSERTs, unique
#      indexes, functions) of N still in place, and no row changed or added
#      beyond what a server writes by running (a sign-in, its jobs);
#   5. N started again after it: it boots, serves the same screens, and the
#      database carries N's definitions again, schema versions and
#      fingerprints included, and every row N-1 left.
#
# What breaks is printed under "findings" and makes the rehearsal fail, but
# going on: the whole way back and forward again is measured in one run, so
# the findings are a list and not the first one. They are written up under
# docs/measurements/ as findings, not fixed here.
#
#   just rehearse rollback                    # N-1 is the newest tag before HEAD
#   PREVIOUS=<commit or tag> just rehearse rollback
#
# With no tag, N-1 is the commit before the newest one that changed a schema
# file: the build a deploy of that change would go back to, and the case where
# going back means an older binary on a newer schema.
#
# Not in `all`: it builds the product twice.
export STORAGE=surrealkv
source "$(dirname "$0")/common.sh"
# A debug server overflowed a worker's default stack answering
# `shell.describe` (2026-12-16, Linux): the menu is the first thing this
# rehearsal asks for. The same stack the debug walks are given (AGENTS.md).
if [ "$PROFILE" = debug ]; then export RUST_MIN_STACK=16777216; fi

if [ -z "${PREVIOUS:-}" ]; then
  PREVIOUS="$(git -C "$ROOT" describe --tags --abbrev=0 HEAD^ 2>/dev/null || true)"
  if [ -z "$PREVIOUS" ]; then
    moved="$(git -C "$ROOT" log -1 --format=%H -- '*.surql')"
    [ -n "$moved" ] || fail "no tag and no schema change to go back past: set PREVIOUS"
    PREVIOUS="$moved^"
  fi
fi
PREVIOUS_COMMIT="$(git -C "$ROOT" rev-parse --short "$PREVIOUS^{commit}" 2>/dev/null)" ||
  fail "no build $PREVIOUS in this repository"
NEXT_COMMIT="$(git -C "$ROOT" rev-parse --short HEAD)"
WORKSPACES="acme works"
FINDINGS="$WORK/findings"
: >"$FINDINGS"
finding() { printf '%s\n' "$*" | tee -a "$FINDINGS" | sed 's/^/  FINDING: /'; }

# The two binaries, each built in a target folder of its own and copied out
# of it. N-1 is never built into the folder N is built in: cargo tells the two
# checkouts' crates apart only by their files' times there, so N-1 and N could
# come out the same binary, or one mixed of both, and the `cmp` below would
# not know (the first try of run C, 2026-12-16). N-1's folder is kept under
# this checkout's target folder, so a second rehearsal of the same N-1 does
# not compile it from nothing.
PREVIOUS_TARGET="$TARGET/rollback-previous"
mkdir -p "$WORK/bin"
say "N-1: $PREVIOUS ($PREVIOUS_COMMIT)"
git clone -q --no-hardlinks "$ROOT" "$WORK/previous" && git -C "$WORK/previous" checkout -q "$PREVIOUS_COMMIT" ||
  fail "no build $PREVIOUS"
if [ "$PROFILE" = release ]; then flag=--release; else flag=; fi
(cd "$WORK/previous" && env $(cd "$ROOT" && just _build-wait 2>/dev/null) CARGO_TARGET_DIR="$PREVIOUS_TARGET" \
  cargo build -q $flag --bin xlarge-server) || fail "N-1 did not build"
cp "$PREVIOUS_TARGET/$PROFILE/xlarge-server" "$WORK/bin/previous"
say "N: this checkout ($NEXT_COMMIT)"
build
cp "$TARGET/$PROFILE/xlarge-server" "$WORK/bin/next"
PREVIOUS_BIN="$WORK/bin/previous"
NEXT_BIN="$WORK/bin/next"
cmp -s "$PREVIOUS_BIN" "$NEXT_BIN" && fail "N-1 and N built the same binary: nothing to go back to"
moved="$(git -C "$ROOT" diff --name-only "$PREVIOUS_COMMIT" HEAD -- '*.surql' 'src/modules/*/module.toml')"
echo "between them: $(git -C "$ROOT" rev-list --count "$PREVIOUS_COMMIT..HEAD") commits, $(printf '%s' "$moved" | grep -c . || true) schema files and manifests:"
printf '%s\n' "$moved" | sed -n '1,12s/^/  /p'

# Every database the rehearsal looks at: the platform's and each workspace's.
snapshot() {
  local name=$1 database
  for database in platform $(printf 't_%s ' $WORKSPACES); do
    python3 "$ROOT/scripts/rehearse/rollback-snapshot.py" "http://127.0.0.1:$DB_PORT" root "$ROOT_PASS" \
      yerly "$database" "$WORK/$name.$database" || fail "the snapshot of $database ($name)"
  done
}

# compare <before> <after> <what is being said>: prints the difference, and a
# finding for each database whose guards, schema versions or rows did not
# survive, or whose rows changed in more than a server writes by running.
compare() {
  local database
  for database in platform $(printf 't_%s ' $WORKSPACES); do
    echo "$database:"
    # Into a file first: a long difference cut short by `head` would stop
    # the comparison itself, and its status would say so, not the data.
    python3 "$ROOT/scripts/rehearse/rollback-snapshot.py" compare "$WORK/$1.$database" "$WORK/$2.$database" \
      >"$WORK/$2.$database.compare" 2>&1
    local status=$?
    cut -c1-240 "$WORK/$2.$database.compare" | head -60
    [ "$status" = 0 ] || finding "$3, in $database: $(grep -cE '^  (GUARD|VERSION|ROWS GONE|ROW CHANGED|ROW ADDED)' "$WORK/$2.$database.compare") guards, schema versions or rows lost or changed (the list above; the whole in $2.$database.compare)"
  done
}

# Servers are started after the database, so everything after the first PID.
stop_servers() {
  local pid
  for pid in "${PIDS[@]:1}"; do
    kill "$pid" 2>/dev/null
    wait "$pid" 2>/dev/null
  done
  PIDS=("${PIDS[0]}")
}

# port_taken <port>: something on this machine accepts a connection there.
# bash's own /dev/tcp, so any listener counts, not only one that speaks HTTP.
port_taken() {
  (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null
}

# serve_all <binary> <label>: one server for each workspace, ports 18801 on;
# prints how many seconds the slower of them took to answer /health. Every
# port is checked before any server starts: a server left behind by a run
# that died would answer /health in place of the one that could not bind, and
# the rehearsal would count its answers as the new build's.
PORTS=()
serve_all() {
  local binary=$1 label=$2 port=18801 tenant started
  PORTS=()
  for tenant in $WORKSPACES; do
    port_taken "$port" &&
      fail "port $port is taken before $label starts for $tenant: a server left behind by an earlier run? Stop it and run again"
    port=$((port + 1))
  done
  port=18801
  started=$(date +%s)
  for tenant in $WORKSPACES; do
    "$binary" --db "$DB" serve --tenant "$tenant" --port "$port" >"$WORK/serve-$label-$tenant.log" 2>&1 &
    PIDS+=($!)
    PORTS+=("$port")
    port=$((port + 1))
  done
  local at=0
  for tenant in $WORKSPACES; do
    port="${PORTS[$at]}"
    at=$((at + 1))
    local pid="${PIDS[$at]}" up=no
    for _ in $(seq 1 $STARTING); do
      curl -sf "http://127.0.0.1:$port/health" >/dev/null && { up=yes; break; }
      kill -0 "$pid" 2>/dev/null || break
      sleep 0.2
    done
    if [ "$up" != yes ]; then
      finding "$label did not boot for $tenant: $(sed 's/\x1b\[[0-9;]*m//g' "$WORK/serve-$label-$tenant.log" | tail -3 | cut -c1-300)"
    fi
  done
  echo "$label answered /health in $(($(date +%s) - started)) s"
  local warned
  warned="$(sed 's/\x1b\[[0-9;]*m//g' "$WORK"/serve-"$label"-*.log | grep -ciE ' (WARN|ERROR) ' || true)"
  echo "$label's logs: $warned warnings and errors at boot"
  sed 's/\x1b\[[0-9;]*m//g' "$WORK"/serve-"$label"-*.log | grep -iE ' (WARN|ERROR) ' |
    sed -E 's/^[^ ]+ +//' | cut -c1-220 | sort | uniq -c | sort -rn | head -8
}

# The screens a workspace's menu offers, read from the shell N describes. A
# menu that could not be read stops the rehearsal: that workspace would have
# no screens to ask, and the other's would pass for both.
# menu <tenant> <port> <token>
menu() {
  action "$2" "$3" shell.describe '{}' >"$WORK/menu.$1.json"
  python3 "$ROOT/scripts/rehearse/rollback-snapshot.py" menu <"$WORK/menu.$1.json" >"$WORK/menu.$1" ||
    fail "N: the menu of $1 could not be read: $(head -c 300 "$WORK/menu.$1.json")"
  sed "s/^/$1 /" "$WORK/menu.$1"
}

# screens <label> <file of screens to open, one per line, as "tenant screen">:
# writes "tenant screen status code" for each to $WORK/<label>.screens.
screens() {
  local label=$1 list=$2 at=0 tenant port token screen answer status code
  : >"$WORK/$label.screens"
  [ "$label" = N ] && : >"$list"
  for tenant in $WORKSPACES; do
    port="${PORTS[$at]}"
    at=$((at + 1))
    token="$(sign_in "$port")"
    if [ -z "$token" ]; then
      finding "$label: the owner of $tenant could not sign in"
      continue
    fi
    if [ "$label" = N ]; then
      menu "$tenant" "$port" "$token" >"$WORK/menu.$tenant.list"
      cat "$WORK/menu.$tenant.list" >>"$list"
    fi
    while read -r owner screen; do
      [ "$owner" = "$tenant" ] || continue
      answer="$(call "$port" "$token" "screen:$screen" '{}')"
      status="$(printf '%s' "$answer" | tail -n 1)"
      code="$(printf '%s' "$answer" | sed '$d' | python3 -c 'import json,sys
try: print(json.load(sys.stdin).get("code") or "-")
except Exception: print("-")' 2>/dev/null)"
      echo "$tenant $screen $status $code" >>"$WORK/$label.screens"
    done <"$list"
  done
  echo "$label opened $(grep -c ' 200 ' "$WORK/$label.screens") of $(wc -l <"$WORK/$label.screens" | tr -d ' ') screens"
}

start_database

say "2. N writes: two workspaces with a day's rows"
BIN="$NEXT_BIN"
xl admin demo-workspace --kind general --tenant acme --owner owner@example.com >/dev/null || fail "the general workspace"
xl admin demo-workspace --kind manufacturing --tenant works --owner owner@example.com >/dev/null || fail "the manufacturing workspace"
for tenant in $WORKSPACES; do
  xl admin user password --tenant "$tenant" --email owner@example.com --password "a long enough password" >/dev/null ||
    fail "$tenant's owner's password"
done
serve_all "$NEXT_BIN" N
screens N "$WORK/main"
# The main screens are those N itself opened, each workspace its own: a
# screen of the menu that needs a record to open (a 4xx) is not one a rollback
# can be asked to open. A workspace that brings no main screen of its own
# stops the rehearsal; a server error on N is a finding of its own.
python3 "$ROOT/scripts/rehearse/rollback-snapshot.py" baseline "$WORK/N.screens" "$WORK/main" $WORKSPACES \
  >"$WORK/N.baseline"
sed 's/^/  /' "$WORK/N.baseline"
grep -q '^NO BASELINE: ' "$WORK/N.baseline" &&
  fail "a workspace has no main screen of its own: $(grep '^NO BASELINE: ' "$WORK/N.baseline" | tr '\n' ' ')"
grep '^SERVER ERROR: ' "$WORK/N.baseline" | while read -r _ _ tenant screen status code; do
  finding "N: $tenant's screen $screen answered $status $code, before any rollback"
done
stop_servers
snapshot N
for tenant in $WORKSPACES; do
  echo "$tenant: $(wc -l <"$WORK/N.t_$tenant.rows" | tr -d ' ') rows, $(awk -F '\t' '$1 == "event"' "$WORK/N.t_$tenant.rules" | wc -l | tr -d ' ') events, $(awk -F '\t' '$1 == "field" && / ASSERT /' "$WORK/N.t_$tenant.rules" | wc -l | tr -d ' ') fields with an ASSERT"
done

say "3. N-1 on the database N left"
serve_all "$PREVIOUS_BIN" N-1
screens N-1 "$WORK/main"
awk '$3 != 200' "$WORK/N-1.screens" | while read -r tenant screen status code; do
  finding "N-1: $tenant's screen $screen answered $status $code (N answered 200)"
done
stop_servers
snapshot N-1
say "   what N-1 left of N"
compare N N-1 "N-1 lost what N left"

say "4. N again, after N-1"
serve_all "$NEXT_BIN" "N-again"
screens N-again "$WORK/main"
awk '$3 != 200' "$WORK/N-again.screens" | while read -r tenant screen status code; do
  finding "N again: $tenant's screen $screen answered $status $code"
done
stop_servers
snapshot N-again
say "   N's own definitions, back"
# Every definition, schema versions and fingerprints included, against what N
# first left. `same` refuses a snapshot that is missing or empty, so two files
# nobody wrote cannot compare equal.
for database in platform $(printf 't_%s ' $WORKSPACES); do
  if python3 "$ROOT/scripts/rehearse/rollback-snapshot.py" same "$WORK/N.$database" "$WORK/N-again.$database" \
    >"$WORK/N-again.$database.same" 2>&1; then
    echo "$database: $(cat "$WORK/N-again.$database.same")"
  else
    cut -c1-240 "$WORK/N-again.$database.same" | head -22
    finding "N again does not carry the definitions it first left in $database: $(tail -1 "$WORK/N-again.$database.same")"
  fi
done
say "   what N kept of the rows N-1 left"
compare N-1 N-again "N again lost what N-1 left"

say "findings: N-1 $PREVIOUS_COMMIT, N $NEXT_COMMIT"
if [ -s "$FINDINGS" ]; then
  sed 's/^/  - /' "$FINDINGS"
  echo "REHEARSAL FAILED: $(wc -l <"$FINDINGS" | tr -d ' ') findings; docs/measurements/ is where they are written up"
  exit 1
fi
echo "none"
say "passed"
