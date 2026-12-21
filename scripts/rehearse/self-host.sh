#!/usr/bin/env bash
# The whole self-hosting story of docs/self-host.md, in Docker, with the kind
# the guide uses: a workshop.
#
#   1. an earlier build installed with `docker compose up`, and a workshop made
#      by one command and used - a customer, a product on the shelf, a repair;
#   2. upgraded to this build the way deploy/README.md says for SurrealDB
#      3.3.5 - a takeout on the earlier build, this build on a new store in the
#      same volume, the takeout imported - and the records it held still there;
#   3. the guide spreadsheets: customers and suppliers, then products;
#   4. a day of work: a repair opened, worked and repaired;
#   5. a backup taken, put back under a new name, and checked - its people, its
#      chain and the records made before the backup.
#
# Each step counts something at the end rather than reading a log.
#
# Found: no file could be written in a Docker install - the volume for files
# was made for root and the server is not root, so a logo, an attachment and a
# spreadsheet were all refused `files.not_written`.
#
#   just rehearse self-host                     # upgrades from 7bf65e6
#   PREVIOUS=<commit> just rehearse self-host   # from another
#
# Like `docker.sh`, this uses nothing on the machine but Docker, git, openssl
# and curl: the whole point is to use only what the guide says. It has a
# project name and a port of its own, so a real deployment on the same machine
# keeps its containers. The secrets the guide makes under `deploy/secrets` are
# made in this run folder and pointed at with a Compose override, so the
# checkout keeps no credential.
# `-e`: a step that fails inside `$( )` stops the drill there, rather than
# leaving an empty value for the next step to trip over.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# Colima shares the home folder, not macOS's /var/folders temporary tree.
WORK_ROOT="${XLARGE_REHEARSAL_TMP:-$ROOT/target}"
mkdir -p "$WORK_ROOT"
WORK="$(mktemp -d "$WORK_ROOT/xlarge-self-host.XXXXXXXX")"
PROJECT="xlarge-drill"
PORT="${PORT:-3012}"
# The build a workshop is upgraded from: the first published commit in this
# repository.
PREVIOUS="${PREVIOUS:-7bf65e6}"
BASE="http://127.0.0.1:$PORT"

say() { printf "\n== %s\n" "$*"; }
fail() {
  printf "REHEARSAL FAILED: %s\n" "$*" >&2
  docker compose -p "$PROJECT" logs --tail 20 2>/dev/null
  exit 1
}
dc() {
  local from=$1
  shift
  local store=()
  # The earlier build's store, which this build never opens (step 2).
  [ "$from" = "$WORK/previous" ] && store=(-f "$WORK/previous.yml")
  docker compose -p "$PROJECT" --env-file "$WORK/.env" \
    -f "$from/deploy/docker-compose.yml" -f "$WORK/secrets.yml" "${store[@]}" "$@"
}
stop_everything() {
  dc "$ROOT" down -v --rmi local >/dev/null 2>&1 || true
  rm -Rf "$WORK"
}
trap stop_everything EXIT
# Docker: the documented install is rehearsed only where there is one.
docker version >/dev/null 2>&1 || fail "no Docker here: this rehearsal runs on a machine with Docker"

# The guide deploy/secrets/*, in this run folder. The three files are what
# Compose mounts; the override tells each stack to read this run.
mkdir -p "$WORK/secrets"
chmod 700 "$WORK/secrets"
openssl rand -hex 32 >"$WORK/secrets/db_password"
printf "USE NS yerly;\nDEFINE USER OVERWRITE xlarge ON NAMESPACE PASSWORD '%s' ROLES OWNER;\n" \
  "$(cat "$WORK/secrets/db_password")" >"$WORK/secrets/namespace.surql"
: >"$WORK/secrets/smtp_url"
# 0644, as in the guide: the containers read them as users of their own, and
# the 0700 folder keeps other local users out.
chmod 644 "$WORK"/secrets/*
# The earlier release gets the same shell-free entrypoint: its pinned database
# image has no /bin/sh, and this drill is about the server upgrade, not that fix.
# Only the earlier release: this build's own file opens its own store.
cat >"$WORK/previous.yml" <<EOF
services:
  database:
    entrypoint:
      - /surreal
      - start
      - --bind
      - 0.0.0.0:8000
      - --import-file
      - /run/secrets/namespace.surql
      - surrealkv:///home/nonroot/xlarge.db
EOF
cat >"$WORK/secrets.yml" <<EOF
secrets:
  db_password:
    file: $WORK/secrets/db_password
  smtp_url:
    file: $WORK/secrets/smtp_url
  namespace_surql:
    file: $WORK/secrets/namespace.surql
EOF

# api <token> <action> <context json>: the answer on one line, and a failure
# when the door refused.
api() {
  local answer status
  answer="$(curl -s -m 60 -w "\n%{http_code}" -X POST "$BASE/api/v1/action" \
    -H "content-type: application/json" ${1:+-H "authorization: Bearer $1"} \
    -d "{\"surfaceId\":\"\",\"action\":\"$2\",\"context\":$3}")"
  status="$(printf "%s" "$answer" | tail -n 1)"
  answer="$(printf "%s" "$answer" | sed "\$d")"
  [ "$status" = 200 ] || fail "$2 answered $status: $answer"
  printf "%s\n" "$answer"
}
# field <name> - one field of the JSON on standard input.
field() { python3 -c "import json,sys; v=json.load(sys.stdin).get('$1'); print('' if v is None else v)"; }
healthy() {
  for _ in $(seq 1 120); do
    curl -sf "$BASE/health" >/dev/null && return 0
    sleep 1
  done
  fail "nothing answers on $PORT"
}

# load <token> <file> <action>: a spreadsheet through the import job, carried
# on until nothing waits; prints "done failed".
load() {
  local token=$1 file=$2 action=$3 id job
  local up
  up="$(curl -s -X POST "$BASE/api/v1/files" -H "authorization: Bearer $token" \
    -H "content-type: text/csv" -H "x-file-name: $(basename "$file")" \
    -H "x-file-retention: scratch" --data-binary "@$file")"
  id="$(printf "%s" "$up" | field id 2>/dev/null || true)"
  [ -n "$id" ] || fail "$(basename "$file") did not go up: $up"
  job="$(api "$token" imports.start "{\"file\":\"$id\",\"action\":\"$action\"}")"
  for _ in $(seq 1 50); do
    job="$(api "$token" imports.commit "{\"id\":\"$(printf "%s" "$job" | field id)\",\"limit\":500}")"
    [ "$(printf "%s" "$job" | field waiting)" = 0 ] && break
  done
  printf "%s %s\n" "$(printf "%s" "$job" | field done)" "$(printf "%s" "$job" | field failed)"
}

say "the build a workshop had: $PREVIOUS"
git clone -q --no-hardlinks "$ROOT" "$WORK/previous" && git -C "$WORK/previous" checkout -q "$PREVIOUS" ||
  fail "no build $PREVIOUS"
cat >"$WORK/.env" <<EOF
XLARGE_DB_PASSWORD=$(openssl rand -hex 16)
XLARGE_TENANT=acme
XLARGE_PORT=$PORT
RUST_LOG=warn
EOF
chmod 600 "$WORK/.env"

say "1. installed: docker compose up"
dc "$WORK/previous" up -d --build >"$WORK/up-previous.log" 2>&1 ||
  fail "the earlier stack did not come up: $(tail -3 "$WORK/up-previous.log")"

say "   a workshop, by one command"
dc "$WORK/previous" exec -T server xlarge-server admin tenant create --tenant acme \
  --name "Acme Workshop" --owner owner@example.com --vertical workshop \
  >"$WORK/create.log" 2>&1 || fail "tenant create: $(tail -3 "$WORK/create.log")"
code="$(grep -o "sign-in code for owner@example.com: [0-9]*" "$WORK/create.log" | awk '{print $NF}')"
[ -n "$code" ] || fail "no sign-in code was printed"
healthy
OWNER="$(api "" auth.sign_in_with_code "{\"email\":\"owner@example.com\",\"code\":\"$code\"}" | field token)"
[ -n "$OWNER" ] || fail "the owner could not sign in with the printed code"

say "   used: a customer, a part on the shelf, a repair opened"
partner="$(api "$OWNER" partners.create '{"name":"Customer before the upgrade","kind":"customer"}' | field id)"
api "$OWNER" products.create '{"sku":"WATER-1","name":"Well water","unit":"KG"}' >/dev/null
api "$OWNER" stock.receive '{"sku":"WATER-1","from":"SUPPLIER","to":"STOCK","qty":"10"}' >/dev/null
opened="$(api "$OWNER" repair.open "{\"product\":\"WATER-1\",\"partner\":\"$partner\",\"description\":\"Leaks at the seal\"}")"
BEFORE_REPAIR="$(printf "%s" "$opened" | field id)"
version="$(printf "%s" "$opened" | field version)"
confirmed="$(api "$OWNER" repair.confirm "{\"id\":\"$BEFORE_REPAIR\",\"version\":$version}")"
version="$(printf "%s" "$confirmed" | field version)"
api "$OWNER" repair.start "{\"id\":\"$BEFORE_REPAIR\",\"version\":$version}" >/dev/null

say "2. upgraded the way the guide says: a takeout on the earlier build, imported by this one"
MOVE=before-surrealdb-4.xlarge
dc "$WORK/previous" exec -T server touch /srv/xlarge/files/maintenance || fail "the maintenance flag"
dc "$WORK/previous" exec -T server xlarge-server admin tenant export --tenant acme \
  --out "/srv/xlarge/files/$MOVE" >/dev/null 2>&1 || fail "the export on the earlier build"
dc "$WORK/previous" exec -T server xlarge-server admin tenant restore-check \
  --file "/srv/xlarge/files/$MOVE" >"$WORK/check.log" 2>&1 || fail "restore-check: $(tail -3 "$WORK/check.log")"
dc "$WORK/previous" stop >/dev/null 2>&1 || fail "the earlier stack did not stop"
dc "$ROOT" up -d --build >"$WORK/up.log" 2>&1 || fail "this build did not come up: $(tail -3 "$WORK/up.log")"
dc "$ROOT" exec -T server xlarge-server admin tenant import --tenant acme --name "Acme Workshop" \
  --file "/srv/xlarge/files/$MOVE" >"$WORK/move.log" 2>&1 || fail "the import: $(tail -3 "$WORK/move.log")"
dc "$ROOT" restart server >/dev/null 2>&1 || fail "the server did not restart"
dc "$ROOT" exec -T server rm -f /srv/xlarge/files/maintenance || fail "the maintenance flag"
sleep 2
healthy
# A session taken before the upgrade is still a session after it.
kept="$(api "$OWNER" partners.list '{"query":"before the upgrade"}' | python3 -c "import json,sys; print(len(json.load(sys.stdin)['rows']))")"
[ "$kept" = 1 ] || fail "the customer made before the upgrade is gone"

shelf="$(api "$OWNER" stock.on_hand '{"sku":"WATER-1"}' | python3 -c "import json,sys; r=json.load(sys.stdin)['rows']; print(r[0]['qty'] if r else '')")"
[ "$shelf" = 10 ] || fail "the stock on the shelf reads '$shelf' after the upgrade"
state="$(api "$OWNER" repair.order "{\"id\":\"$BEFORE_REPAIR\"}" | field state)"
[ "$state" = under_repair ] || fail "the repair made before the upgrade is '$state'"
echo "kept: the customer, $shelf on the shelf, the repair $state"

say "3. the workshop spreadsheets"
cat >"$WORK/customers.csv" <<EOF
code,name,kind
CUST-0001,Well Water Co,customer
CUST-0002,Mountain Spring,customer
EOF
cat >"$WORK/products.csv" <<EOF
sku,name,unit,barcode,customs_code
PUMP-1,Dosing pump,PCS,8690000000017,841319000000
SEAL-1,Seal,PCS,8690000000024,401693009000
EOF
for sheet in "customers.csv partners.create 2" "products.csv products.create 2"; do
  set -- $sheet
  result="$(load "$OWNER" "$WORK/$1" "$2")"
  [ "$result" = "$3 0" ] || fail "$1 loaded as done/failed $result"
  echo "$1: $3 rows in, none refused"
done

say "4. a day of work: a repair opened, worked and repaired"
customer="$(api "$OWNER" partners.list '{"query":"CUST-0001"}' | python3 -c "import json,sys; print(next(r['id'] for r in json.load(sys.stdin)['rows'] if r.get('code') == 'CUST-0001'))")"
opened="$(api "$OWNER" repair.open "{\"product\":\"PUMP-1\",\"partner\":\"$customer\",\"description\":\"Leaks at the seal\"}")"
repair="$(printf "%s" "$opened" | field id)"
version="$(printf "%s" "$opened" | field version)"
confirmed="$(api "$OWNER" repair.confirm "{\"id\":\"$repair\",\"version\":$version}")"
version="$(printf "%s" "$confirmed" | field version)"
started="$(api "$OWNER" repair.start "{\"id\":\"$repair\",\"version\":$version}")"
version="$(printf "%s" "$started" | field version)"
with="$(api "$OWNER" repair.add_labour "{\"id\":\"$repair\",\"version\":$version,\"description\":\"Replaced the seal\",\"hours\":\"1\",\"rate\":\"600\",\"vat\":\"KDV20\"}")"
version="$(printf "%s" "$with" | field version)"
done="$(api "$OWNER" repair.repair "{\"id\":\"$repair\",\"version\":$version}")"
state="$(printf "%s" "$done" | field state)"
[ "$state" = repaired ] || fail "the repair is '$state', not repaired"
echo "the repair: $state"

say "5. a backup, put back under a new name, and checked"
BACKUP="acme-$(date +%F).xlarge"
dc "$ROOT" exec -T server xlarge-server admin tenant export --tenant acme \
  --out "/srv/xlarge/files/$BACKUP" >/dev/null 2>&1 || fail "export"
dc "$ROOT" cp "server:/srv/xlarge/files/$BACKUP" "$WORK/$BACKUP" >/dev/null 2>&1 ||
  fail "copy the takeout out of the container"
dc "$ROOT" exec -T server xlarge-server admin tenant import --tenant acme_restored \
  --name "Acme Workshop (restored)" --file "/srv/xlarge/files/$BACKUP" >"$WORK/import.log" 2>&1 ||
  fail "import: $(tail -3 "$WORK/import.log")"
people="$(dc "$ROOT" exec -T server xlarge-server admin user list --tenant acme_restored 2>/dev/null | grep -c "@example.com" || true)"
[ "$people" = 1 ] || fail "the restored workspace has $people people, not 1"
chain="$(dc "$ROOT" exec -T server xlarge-server admin audit --tenant acme_restored 2>/dev/null)"
printf "%s\n" "$chain" | grep -q "whole" || fail "the restored chain: $chain"

# The records made before the backup are in the restored workspace itself.
dc "$ROOT" exec -T server xlarge-server admin tenant export --tenant acme_restored \
  >"$WORK/restored.xlarge" 2>"$WORK/restored-export.log" || fail "export of the restored workspace"
for record in "Customer before the upgrade" "WATER-1" "CUST-0001" "PUMP-1" "Leaks at the seal"; do
  grep -qF "$record" "$WORK/restored.xlarge" || fail "the restored workspace lost $record"
done
echo "restored: $people person, $(printf "%s\n" "$chain" | grep -oE "whole: [0-9]+ entr(y|ies)"), and every record made before the backup"

# The guide one command is the same check, restored under a throwaway name.
checked="$(dc "$ROOT" exec -T server xlarge-server admin tenant restore-check \
  --tenant acme --dir /srv/xlarge/files)"

printf "%s\n" "$checked" | grep -qF "the chain is whole:" || fail "restore-check: $checked"
printf "%s\n" "$checked" | sed "s/^/  /"

say "passed"
