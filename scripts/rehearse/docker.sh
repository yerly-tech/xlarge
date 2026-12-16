#!/usr/bin/env bash
# The documented install, run the way somebody who has never seen this
# repository would run it: the commands in `deploy/README.md`, in that order,
# against the image the Dockerfile builds.
#
# Found: the database image tag did not exist, so the first command failed; the
# database could not write to its own volume; and the server stopped because
# the workspace it was told to answer for did not exist yet, which left the
# container restarting and the next command in the guide impossible to run.
#
# This one does not use common.sh: nothing here runs outside Docker, and the
# whole point is to use only what the guide says. It runs on GitHub's
# machines (.github/workflows/self-host-drill.yml, by hand) or on any machine
# with Docker.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# Colima shares the home folder, not macOS's /var/folders temporary tree.
WORK_ROOT="${XLARGE_REHEARSAL_TMP:-$ROOT/target}"
mkdir -p "$WORK_ROOT"
# Spelled out rather than with `-t`: see the note in common.sh.
WORK="$(mktemp -d "$WORK_ROOT/xlarge-docker-rehearsal.XXXXXXXX")"
COMPOSE="$ROOT/deploy/docker-compose.yml"
# Its own project name and its own env file, so a real deployment on this
# machine keeps its containers and its volumes.
PROJECT="xlarge-rehearsal"
PORT="${PORT:-3011}"
dc() {
  docker compose -p "$PROJECT" --env-file "$WORK/.env" -f "$COMPOSE" -f "$WORK/secrets.yml" "$@"
}

say() { printf '\n== %s\n' "$*"; }
fail() { printf 'REHEARSAL FAILED: %s\n' "$*" >&2; dc logs --tail 20 2>/dev/null; exit 1; }
stop_everything() {
  dc down -v >/dev/null 2>&1
  rm -rf "$WORK"
}
trap stop_everything EXIT

# Docker: the documented install is rehearsed only where there is one.
docker version >/dev/null 2>&1 || fail "no Docker here: this rehearsal runs on a machine with Docker"
lsof -i ":$PORT" >/dev/null 2>&1 && fail "port $PORT is busy; PORT=<free port> just rehearse docker"

say "the guide's first step: an env file with values of your own"
[ -e "$WORK/.env" ] || {
  sed '/^XLARGE_DB_PASSWORD=/d' "$ROOT/deploy/.env.example" >"$WORK/.env"
  sed "s/^XLARGE_PORT=.*/XLARGE_PORT=$PORT/" "$WORK/.env" >"$WORK/.env.port"
  mv "$WORK/.env.port" "$WORK/.env"
  chmod 600 "$WORK/.env" && openssl rand -hex 32 | sed 's/^/XLARGE_DB_PASSWORD=/' >>"$WORK/.env"
}

# The guide's deploy/secrets/*, with its modes, in this run folder: the override
# points Compose at them, so the checkout keeps no credential.
say "the three secret files"
mkdir -p "$WORK/secrets"
chmod 700 "$WORK/secrets"
openssl rand -hex 32 >"$WORK/secrets/db_password"
printf "USE NS yerly;\nDEFINE USER OVERWRITE xlarge ON NAMESPACE PASSWORD '%s' ROLES OWNER;\n" \
  "$(cat "$WORK/secrets/db_password")" >"$WORK/secrets/namespace.surql"
[ -e "$WORK/secrets/smtp_url" ] || : >"$WORK/secrets/smtp_url"
chmod 644 "$WORK"/secrets/*
cat >"$WORK/secrets.yml" <<EOF
secrets:
  db_password:
    file: $WORK/secrets/db_password
  smtp_url:
    file: $WORK/secrets/smtp_url
  namespace_surql:
    file: $WORK/secrets/namespace.surql
EOF

say "docker compose up"
dc up -d --build >"$WORK/up.log" 2>&1 || fail "the stack did not come up: $(tail -3 "$WORK/up.log")"

# The workspace does not exist yet, and the guide's next command runs inside
# this container. A server that stopped here could never be asked to make one.
say "the server stays up while it has no workspace"
for _ in $(seq 1 20); do
  state="$(dc ps --format '{{.Service}} {{.State}}' | awk '$1 == "server" { print $2 }')"
  [ "$state" = running ] || fail "the server is $state before the workspace exists"
  sleep 0.5
done
echo "still running after ten seconds"

say "the guide's second step: a workspace and an owner"
dc exec -T server xlarge-server admin tenant create \
  --tenant acme --name "Acme" --owner you@example.com >"$WORK/create.log" 2>&1 ||
  fail "tenant create: $(tail -3 "$WORK/create.log")"
cat "$WORK/create.log"
CODE="$(sed -n 's/.*sign-in code for [^:]*: \([0-9]*\).*/\1/p' "$WORK/create.log")"
[ -n "$CODE" ] || fail "no sign-in code was printed"

say "the server picks the workspace up by itself"
for _ in $(seq 1 40); do
  curl -sf "http://127.0.0.1:$PORT/health" >/dev/null && break
  sleep 1
done
curl -sf "http://127.0.0.1:$PORT/health" >/dev/null || fail "nothing answers on $PORT"

say "the address in the guide serves the web client"
page="$(curl -s "http://127.0.0.1:$PORT/")"
printf '%s' "$page" | grep -q '<script' || fail "that is not the web client"
echo "$(printf '%s' "$page" | wc -c | tr -d ' ') bytes of index.html"

say "the owner signs in with the printed code"
token="$(curl -s -X POST "http://127.0.0.1:$PORT/api/v1/action" \
  -H 'content-type: application/json' \
  -d "{\"surfaceId\":\"\",\"action\":\"auth.sign_in_with_code\",\"context\":{\"email\":\"you@example.com\",\"code\":\"$CODE\"}}" |
  python3 -c 'import json,sys; print(json.load(sys.stdin).get("token",""))')"
[ -n "$token" ] || fail "the code did not open the door"

say "and opens a screen"
status="$(curl -s -o /dev/null -w '%{http_code}' -X POST "http://127.0.0.1:$PORT/api/v1/action" \
  -H 'content-type: application/json' -H "authorization: Bearer $token" \
  -d '{"surfaceId":"","action":"screen:partners.list","context":{}}')"
echo "the partner screen: $status"
[ "$status" = 200 ] || fail "the first screen does not open"

say "what the chain says happened"
chain="$(dc exec -T server xlarge-server admin audit --tenant acme)"
echo "$chain"
[[ "$chain" == *whole* ]] || fail "the chain is not whole"
say "passed"
