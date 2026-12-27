#!/usr/bin/env bash
# A fresh SurrealKV store with the serving process as PID 1, as in Compose.
set -euo pipefail
cd "$(dirname "$0")/../.."
binary=$(realpath "${1:-target/debug/xlarge-server}")
fixture=$PWD/src/apps/server/tests/fixtures/surrealdb-3.3.5/workspace.json
image=$(awk '/image: surrealdb\/surrealdb:/ {print $2; exit}' deploy/docker-compose.yml)
dir=$(mktemp -d)
net=xlarge-restore-${dir##*.}
db=$net-db
server=$net-server
cleanup() {
  docker rm -fv "$server" "$db" >/dev/null 2>&1 || true
  docker network rm "$net" >/dev/null 2>&1 || true
  rm -f "$dir/namespace.surql" "$dir/password"
  rmdir "$dir"
}
trap cleanup EXIT
umask 077
openssl rand -hex 24 > "$dir/password"
printf "USE NS yerly; DEFINE USER OVERWRITE xlarge ON NAMESPACE PASSWORD '%s' ROLES OWNER;\n" "$(cat "$dir/password")" > "$dir/namespace.surql"
chmod 640 "$dir/namespace.surql" "$dir/password"
docker network create --internal "$net" >/dev/null
docker run -d --name "$db" --network "$net" --group-add "$(id -g)" --memory 1g \
  -v "$dir/namespace.surql:/namespace.surql:ro" -v /home \
  -e SURREAL_USER=root -e SURREAL_PASS="$(openssl rand -hex 24)" \
  "$image" start --bind 0.0.0.0:8000 --import-file /namespace.surql \
  surrealkv:///home/nonroot/xlarge-v4.db >/dev/null
for attempt in {1..30}; do
  if docker exec "$db" /surreal is-ready --endpoint http://localhost:8000 2>/dev/null; then break; fi
  sleep 1
done
docker run -d --name "$server" --network "$net" --group-add "$(id -g)" \
  -v "$binary:/server:ro" -v "$fixture:/backup:ro" -v "$dir/password:/password:ro" \
  -e XLARGE_DB="ws://$db:8000" -e XLARGE_NS=yerly -e XLARGE_DB_LEVEL=namespace \
  -e XLARGE_DB_USER=xlarge -e XLARGE_DB_PASS_FILE=/password -e XLARGE_FILES=/files \
  -e XLARGE_LISTEN=0.0.0.0 -e XLARGE_TENANT=acme debian:trixie-slim /server serve >/dev/null
docker exec "$server" mkdir -p /files
docker exec "$server" touch /files/maintenance
docker exec "$server" /server admin tenant import --tenant acme --file /backup --over-deleted || {
  result=$?
  docker logs "$server"
  exit "$result"
}
docker exec "$server" /server admin tenant list | grep -E '^acme[[:space:]]+active'
# Serving starts on the next workspace poll, once schema checks finish.
for attempt in {1..30}; do
  if docker exec "$server" /server health 2>/dev/null; then
    docker exec "$server" rm /files/maintenance
    exit 0
  fi
  sleep 1
done
docker logs "$server"
exit 1
