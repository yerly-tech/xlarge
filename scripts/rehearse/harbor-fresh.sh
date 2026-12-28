#!/usr/bin/env bash
# Run Harbor's CLI against an isolated Linux Compose project with empty
# volumes. Supply the locally built Harbor and server binaries, in that order.
set -euo pipefail
cd "$(dirname "$0")/../.."
harbor=$(realpath "${1:-target/debug/xlarge}")
server=$(realpath "${2:-target/debug/xlarge-server}")
test -x "$harbor" && test -x "$server" || exit 1
tmp=$(mktemp -d)
export REAL_DOCKER
REAL_DOCKER=$(command -v docker)
export DRILL=$tmp
export COMPOSE_PROJECT_NAME=harbor-drill-$(openssl rand -hex 6)
compose() {
  "$REAL_DOCKER" compose -p "$COMPOSE_PROJECT_NAME" -f "$tmp/install/compose.yml" -f "$tmp/local.yml" "$@"
}
cleanup() {
  if test -e "$tmp/install/compose.yml"; then
    compose down -v >/dev/null 2>&1 || true
  fi
  "$REAL_DOCKER" image rm "$COMPOSE_PROJECT_NAME" >/dev/null 2>&1 || true
  rm -rf "$tmp"
}
trap cleanup EXIT
# Use the release server's uid, files directory and command. Bind the
# binary to avoid copying it into a layer. No ports or external network.
docker build -q -t "$COMPOSE_PROJECT_NAME" - <<'IMAGE'
FROM debian:trixie-slim
RUN useradd --system --create-home --uid 10001 xlarge && mkdir -p /srv/xlarge/files && chown -R xlarge:xlarge /srv/xlarge
USER xlarge
WORKDIR /srv/xlarge
ENV XLARGE_LISTEN=0.0.0.0 XLARGE_PORT=3001
ENTRYPOINT ["xlarge-server"]
CMD ["serve"]
IMAGE
cat > "$tmp/local.yml" <<LOCAL
services:
  server:
    image: $COMPOSE_PROJECT_NAME
    volumes:
      - "$server:/usr/local/bin/xlarge-server:ro"
  caddy:
    ports: !reset []
networks:
  inside:
    internal: true
LOCAL
# Harbor supplies -f explicitly. Append the local overrides to every
# Compose invocation without changing the generated file or its secrets.
cat > "$tmp/docker" <<'DOCKER'
#!/usr/bin/env bash
set -eu
if [[ $1 == compose && $2 == -f ]]; then
  exec "$REAL_DOCKER" compose -p "$COMPOSE_PROJECT_NAME" -f "$3" -f "$DRILL/local.yml" "${@:4}"
fi
exec "$REAL_DOCKER" "$@"
DOCKER
chmod +x "$tmp/docker"
db=$(awk '/image: surrealdb\/surrealdb:/ {print $2; exit}' deploy/docker-compose.yml)
version=${db#*:v}
digest=$(docker image inspect "$COMPOSE_PROJECT_NAME" -f '{{.Id}}')
cat > "$tmp/release.json" <<JSON
{
  "version":"0.1.0",
  "database_version":"${version%@*}",
  "images":{
    "database":{"image":"surrealdb/surrealdb","digest":"${db#*@}"},
    "server":{"image":"$COMPOSE_PROJECT_NAME","digest":"$digest"},
    "caddy":{"image":"caddy","digest":"sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0"}
  }
}
JSON
export PATH="$tmp:$PATH"
"$harbor" --install-dir "$tmp/install" install --manifest "$tmp/release.json" --unsigned-manifest \
  --backup-dir "$tmp/backups" --domain xl.example.com --email admin@example.com > "$tmp/result"
test "$(stat -c %a "$tmp/install/secrets")" = 700
for file in "$tmp/install/secrets/"*; do
  test $(( 8#$(stat -c %a "$file") & 7 )) = 0
done
compose exec -T server xlarge-server admin tenant list | grep -E '^acme[[:space:]]+active'
for attempt in {1..30}; do
  if [[ $(compose ps --status running --format '{{.Health}}' | grep -cx healthy) == 3 ]]; then
    compose exec -T server xlarge-server health
    compose ps --format '{{.Service}} {{.Health}}'
    exit 0
  fi
  sleep 5
done
compose ps
exit 1
