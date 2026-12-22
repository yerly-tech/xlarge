#!/bin/sh
# A takeout of every workspace, once when the stack starts and then every
# night, the newest fourteen of each kept (spec 006). Runs in a stack's
# `backup` service, with the server's own binary; it travels in the server's
# image, so every stack that takes out uses the one beside the binary it was
# built with.
#
#   xlarge-backup        the loop the container runs
#   xlarge-backup once   one round, then out: non-zero when a takeout failed.
#                        Run it before an upgrade changes the stack.
#
# If the database is still starting, retry only the workspace list every
# 30 seconds for up to 10 minutes. Before an upgrade, once waits at most
# 3 seconds between attempts in total. Exports are never retried here.
#
# A takeout is written under a temporary name and moved into place only when
# it is whole, so a restore never picks up half a file.
set -u
umask 077
KEEP=14
retry_seconds=${XLARGE_BACKUP_RETRY_SECONDS:-30}
wait_seconds=${XLARGE_BACKUP_WAIT_SECONDS:-600}
if [ "${1:-}" = once ] && [ "$wait_seconds" -gt 3 ]; then
  wait_seconds=3
fi
# Where the takeouts go: a folder of the host's, one per stack, mounted here.
dir=${XLARGE_BACKUPS:-/backups}
mkdir -p "$dir" || exit 1
chmod 700 "$dir" || exit 1

one_round() {
  # `tenant list` prints the key first and the state second; a deleted
  # workspace has nothing left to take out.
  # A list that cannot be read is a failed round, not an empty one.
  remaining=$wait_seconds
  until keys=$(xlarge-server admin tenant list); do
    if [ "$remaining" -le 0 ] || [ "$retry_seconds" -le 0 ]; then
      echo "takeout FAILED: no list of workspaces" >&2
      return 1
    fi
    delay=$retry_seconds
    if [ "$delay" -gt "$remaining" ]; then
      delay=$remaining
    fi
    sleep "$delay"
    remaining=$((remaining - delay))
  done
  day=$(date -u +%F)
  failed=0
  for key in $(printf '%s\n' "$keys" | awk '$2 != "deleted" { print $1 }'); do
    out="$dir/$key-$day.xlarge"
    if xlarge-server admin tenant export --tenant "$key" --out "$out.part"; then
      mv "$out.part" "$out"
      echo "takeout: $out ($(wc -c < "$out") bytes)"
    else
      rm -f "$out.part"
      echo "takeout FAILED: $key" >&2
      failed=1
    fi
    # The newest fourteen of this workspace, by the day in the name.
    ls -1 "$dir/$key"-*.xlarge 2>/dev/null | sort -r | tail -n +$((KEEP + 1)) | while read -r old; do
      rm -f "$old"
    done
  done
  # A round in which every workspace was taken out leaves this behind, fresh:
  # a stack with no workspace yet has no takeout to be healthy by, and its
  # healthcheck reads this instead.
  if [ "$failed" = 0 ]; then
    touch "$dir/.whole"
    chmod 600 "$dir/.whole" || failed=1
  fi
  return $failed
}

if [ "${1:-}" = once ]; then
  one_round
  exit $?
fi

while true; do
  one_round
  sleep 86400
done
