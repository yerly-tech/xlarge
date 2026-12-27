#!/usr/bin/env bash
# What an empty server costs: the serving process started on a database with no
# workspace in it, with every door the hosted stack opens, and the most memory
# it held from its first instruction until it had settled. It fails when that
# grows past CEILING_MIB.
#
#   just start-memory
#
# Measured on 2026-12-04 (a 24 GB Mac, release): 58 to 75 MiB over five runs, and
# 1,306 MiB on the commit before 15b0848f, where every route held a copy of the
# registry.
source "$(dirname "$0")/common.sh"

PORT=${PORT:-18533}
MEANING_PORT=${MEANING_PORT:-18534}
# How long the server is watched once it answers: the first tick of the jobs
# and the help articles' vectors are part of a start.
SETTLE=${SETTLE:-20}
# Linux, 2026-12-26 UTC, x86_64 Xeon Platinum 8573C VM, 16 GiB limit, glibc 2.41:
# five release starts peaked at 97,396 to 98,444 KiB. Add a third to the
# highest peak and round up to the next 10 MiB.
case "$(uname -s)" in
  Darwin) CEILING_MIB=${CEILING_MIB:-90} ;;
  Linux) CEILING_MIB=${CEILING_MIB:-130} ;;
  *) CEILING_MIB=${CEILING_MIB:-1200} ;;
esac

# A stand-in for the meaning service, so the help is read at boot as it is on
# the hosted stack. Its vectors say nothing; their number and size are real.
cat >"$WORK/meaning.py" <<'PY'
import http.server, json, sys

class Embed(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        asked = json.loads(self.rfile.read(int(self.headers["content-length"])))
        body = json.dumps({
            "model": "stand-in", "revision": "1", "dimension": 384,
            "vectors": [[0.05] * 384 for _ in asked["texts"]],
        }).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass

http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Embed).serve_forever()
PY

# A binary named by hand is measured as it is; otherwise this checkout's.
[ -n "${XLARGE_BIN:-}" ] || build
start_database
python3 "$WORK/meaning.py" "$MEANING_PORT" &
PIDS+=($!)
sleep 1

say "an empty server, $PROFILE build"
log="$WORK/serve-$PORT.log"
timed=""
[ "$(uname -s)" = Darwin ] && timed="/usr/bin/time -l"
$timed "$BIN" --db "$DB" --helper on --connector on --scripts on --dealer-door on \
  --instrument-door on --pos on --meaning-url "http://127.0.0.1:$MEANING_PORT" \
  serve --domain memory.localhost --port "$PORT" >"$log" 2>&1 &
started=$!
PIDS+=("$started")
wait_until_serving "$PORT" "$log"
server=$started
if [ -n "$timed" ]; then
  # The server is `time`'s child, and stopping `time` leaves it running.
  server=$(pgrep -P "$started" | head -1)
  PIDS+=("$server")
fi
curl -s -o /dev/null -w 'first request: %{time_total} s\n' "http://127.0.0.1:$PORT/api/v1/apps"
sleep "$SETTLE"
curl -s "http://127.0.0.1:$PORT/debug/memory"; echo
resting=$(ps -o rss= -p "$server" | awk '{ printf "%.0f", $1 / 1024 }')
# The most it ever held: Linux keeps it while the process lives, and a Mac's
# `time -l` says it, in bytes, once the process has ended.
# Round up so even one KiB over the Linux ceiling fails.
peak=$(awk '/^VmHWM/ { print int(($2 + 1023) / 1024) }' "/proc/$server/status" 2>/dev/null)
kill "$server"
wait "$started" 2>/dev/null
[ -n "$peak" ] || peak=$(awk '/maximum resident set size/ { printf "%.0f", $1 / 1048576 }' "$log")
[ -n "$peak" ] || fail "the server's peak could not be read: $(tail -3 "$log")"
echo "resting ${resting:-?} MiB, peak $peak MiB, ceiling $CEILING_MIB MiB"
[ "$peak" -le "$CEILING_MIB" ] ||
  fail "an empty server held $peak MiB, over $CEILING_MIB MiB"
