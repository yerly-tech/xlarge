#!/usr/bin/env bash
# How much memory one server holds as workspaces grow (spec 151).
#
# One SurrealDB, one `xlarge-server serve --domain`, meaning off. Each workspace is
# the demo's laboratory: `a_day`, three people, three followed screens opened,
# one bell listener, one YerlyBot turn. Then a short burst of lists and one
# write each. RSS is sampled idle after the seed, with the streams and the
# turn held, at the peak of the burst, after the streams close, and again
# once the workspaces have been idle (spec 154). The server is given
# XLARGE_WORKSPACE_IDLE_SECS (fifteen minutes when unset) and the sample
# waits that long plus one sweep.
#
# The sample card follows its conversation (`talk.on` puts `_follow` on the
# screen). The partners list and the worklist are not followable in this
# build: they are opened, and an SSE is kept only where the screen asks for
# one. Nothing here adds a follow the product does not have.
#
# A release build refuses the in-process scripted stand-in, and the company
# model only calls a public https address. The turn is held by a local model
# the operator named (`XLARGE_LOCAL_MODELS`) at a stub on this machine. The
# stub answers `help.search` and then waits. The hold measured is the
# server's, not a model's.
#
#   STORAGE=surrealkv PROFILE=release WORKSPACES=1,10,50,200 just rehearse many-tenants-memory
#
# Prints the spec's table and writes
# docs/measurements/151-many-tenants-<date>-<machine>.json
# (`mac` unless XLARGE_BENCH_MACHINE says otherwise). OUT= writes somewhere
# else, which is how spec 154 kept its own file. The throwaway container run
# measures the hosted service's limits, read from its compose file, which is
# not in this repository: XLARGE_HOSTED_COMPOSE=<that file> turns the run on,
# COMPOSE=0 skips it, and COMPOSE=1 without the file stops. COMPOSE_WORKSPACES=1,10
# names the sizes that container run uses (default 10). The live box is never contacted: the container run
# refuses a docker context that is not a local unix socket, and it does not
# pull an image. The throwaway compose directory is target/rehearse under this repo,
# not mktemp's /var/folders: Colima mounts the home folder, and a secret file
# outside a mounted path does not exist in the VM. The script says so and
# stops before it builds. The native run keeps its own temporary directory.
#
# Asserts only a collapse: RSS that jumps an order of magnitude between two
# neighbouring N, or a process killed. A load that did not open every stream
# is written in the file and is not a failure. The numbers are the point.
#
# Ports before common.sh, which reads DB_PORT as it is sourced and otherwise
# takes 18000, the port the other rehearsals share.
DB_PORT="${DB_PORT:-18720}"
PORT="${PORT:-18721}"
STUB_PORT="${STUB_PORT:-18722}"
COMPOSE_PORT="${COMPOSE_PORT:-18731}"
# A fixed inside network gives the load one known proxy address, so the
# per-person X-Forwarded-For the native run trusts is trusted here too. Without
# it every caller is the gateway and the door counts them as one.
COMPOSE_SUBNET="${COMPOSE_SUBNET:-172.31.151.0/24}"
COMPOSE_GATEWAY="${COMPOSE_GATEWAY:-172.31.151.1}"
COMPOSE_HOST_ALIAS=host-gateway
source "$(dirname "$0")/common.sh"
# A killed server is this script stopping it on purpose. Monitor mode would
# print that as if the job had crashed.
set +m

WORKSPACES="${WORKSPACES:-1}"
SECONDS_OF_LOAD="${SECONDS_OF_LOAD:-20}"
HOSTED_COMPOSE="${XLARGE_HOSTED_COMPOSE:-}"
if [ -n "$HOSTED_COMPOSE" ]; then COMPOSE="${COMPOSE:-1}"; else COMPOSE="${COMPOSE:-0}"; fi
# The throwaway container run's sizes. Spec 151 asked for one run at N=10;
# the 2026-11-09 Linux rehearsal takes N=1 beside it so the first point is
# known before the cap is reached.
COMPOSE_WORKSPACES="${COMPOSE_WORKSPACES:-10}"
DOMAIN=lab.test
OWNER=owner@example.com
PASSWORD="a long enough password"
PROJECT=xlarge-151-throwaway
DATE=$(date +%F)
MACHINE="${XLARGE_BENCH_MACHINE:-mac}"
# Which allocator the binary under test carries (spec 151, 2026-11-09). The
# binary is built by the caller with the matching cargo feature; this only
# labels the record, so two runs are never read as one.
ALLOCATOR="${XLARGE_ALLOCATOR:-system}"
OUT="${OUT:-$ROOT/docs/measurements/151-many-tenants-$DATE-$MACHINE.json}"
# How long a workspace with no request keeps its connections, and how long
# this driver waits after the streams close before sampling that RSS. The
# sweep ticks at half the idle time, at most every 15s. A closed follow is
# noticed at the next keep-alive, so the wait adds that slack on top of one
# idle period and one tick.
IDLE_SECS="${XLARGE_WORKSPACE_IDLE_SECS:-900}"
case "$IDLE_SECS" in
  ''|*[!0-9]*) IDLE_SECS=900 ;;
esac
if [ "$IDLE_SECS" -lt 1 ]; then IDLE_SECS=1; fi
IDLE_TICK=15
IDLE_HALF=$((IDLE_SECS / 2))
if [ "$IDLE_HALF" -lt "$IDLE_TICK" ]; then IDLE_TICK=$IDLE_HALF; fi
if [ "$IDLE_TICK" -lt 1 ]; then IDLE_TICK=1; fi
IDLE_WAIT=$((IDLE_SECS + IDLE_TICK + 50))
# The model's HTTP call gives up at 120s. The stub returns before that even
# when this driver is slow, so a stall cannot pin the turn past the client.
STUB_CAP=110

STUB_PID=
COMPOSE_FILE=
COMPOSE_WORK=
PROTOCOL_FAILED=0

finish() {
  local status=$?
  if [ -n "${STUB_PID:-}" ]; then kill "$STUB_PID" 2>/dev/null || true; fi
  if [ -n "${COMPOSE_FILE:-}" ]; then
    docker compose -p "$PROJECT" -f "$COMPOSE_FILE" down -v >/dev/null 2>&1 || true
  fi
  # The secret file lived here. Only this rehearsal's own directory: a wrong
  # value must not become `rm -rf` of something else.
  case "${COMPOSE_WORK:-}" in
    "$ROOT/target/rehearse/xlarge-rehearsal."*) rm -rf "$COMPOSE_WORK" ;;
  esac
  stop_everything "$status"
}
trap finish EXIT

case "$COMPOSE" in
  0|1) ;;
  *) fail "COMPOSE is 0 or 1" ;;
esac
case "$SECONDS_OF_LOAD" in
  ''|*[!0-9]*) fail "SECONDS_OF_LOAD wants a number" ;;
esac
[ "$SECONDS_OF_LOAD" -le 60 ] ||
  fail "SECONDS_OF_LOAD is at most 60: the model call cannot be held longer than that"

IFS=',' read -r -a SIZES <<<"$WORKSPACES"
[ "${#SIZES[@]}" -ge 1 ] || fail "WORKSPACES names at least one N"
for N in "${SIZES[@]}"; do
  case "$N" in
    ''|*[!0-9]*) fail "WORKSPACES wants numbers, got $N" ;;
  esac
  # Zero is the process floor: one server, no workspace opened (spec 176,
  # step 1). Every other size still asks for at least one.
  [ "$N" -ge 0 ] || fail "WORKSPACES wants zero or a positive N"
done
IFS=',' read -r -a COMPOSE_SIZES <<<"$COMPOSE_WORKSPACES"
[ "${#COMPOSE_SIZES[@]}" -ge 1 ] || fail "COMPOSE_WORKSPACES names at least one N"
for N in "${COMPOSE_SIZES[@]}"; do
  case "$N" in
    ''|*[!0-9]*) fail "COMPOSE_WORKSPACES wants numbers, got $N" ;;
  esac
  [ "$N" -ge 1 ] || fail "COMPOSE_WORKSPACES wants a positive N"
done

os=$(uname -s)
case "$os" in
  Darwin) os=macos ;;
  Linux) os=linux ;;
esac
arch=$(uname -m)
case "$arch" in
  arm64) arch=aarch64 ;;
esac
if [ "$(uname -s)" = Darwin ]; then
  cpus=$(sysctl -n hw.ncpu)
else
  cpus=$(nproc)
fi
SURREAL_VERSION=$("$SURREAL" version 2>/dev/null | head -1)

# A value under a service in the hosted compose file, so a limit changed
# there is the limit measured here.
hosted_field() {
  awk -v svc="$1" -v key="$2" '
    $0 ~ "^  " svc ":$" { on=1; next }
    on && /^  [A-Za-z]/ { exit }
    on && $1 == key ":" { gsub(/"/, "", $2); print $2; exit }
  ' "$HOSTED_COMPOSE"
}

# Where Colima recorded the directories it bind-mounts. The generated lima
# file lists them; an empty mounts list in colima.yaml is written there as
# the home folder (`~`). Not Colima: prints nothing and returns 1.
colima_lima_yaml() {
  local socket profile instance home
  socket=${endpoint#unix://}
  case "$socket" in
    */.colima/*/docker.sock) ;;
    *) return 1 ;;
  esac
  profile=$(basename "$(dirname "$socket")")
  home=$(dirname "$(dirname "$socket")")
  case "$profile" in
    default) instance=colima ;;
    *) instance="colima-$profile" ;;
  esac
  printf '%s\n' "$home/_lima/$instance/lima.yaml"
}

# Stop when `dir` is not inside a directory this Docker bind-mounts.
# Colima's VM then reports the secret file as a bind source that does not
# exist, which is what /var/folders produced. A Linux engine shares the
# host, so `/` is the whole list.
refuse_outside_mount() {
  local dir lima py mount canon shown under
  dir=$(cd "$1" && pwd -P)
  : >"$COMPOSE_WORK/mounts.txt"
  if lima=$(colima_lima_yaml); then
    [ -f "$lima" ] || fail "Colima has no mount list at $lima"
    python3 - "$lima" >"$COMPOSE_WORK/mounts.txt" <<'PY'
import os, sys
lines = open(sys.argv[1], encoding="utf-8").read().splitlines()
in_mounts = False
found = False
for line in lines:
    if line.startswith("mounts:"):
        in_mounts = True
        continue
    if in_mounts and line and not line[0].isspace() and not line.startswith("#"):
        break
    if not in_mounts:
        continue
    stripped = line.strip()
    loc = None
    if stripped.startswith("- location:"):
        loc = stripped.split(":", 1)[1].strip()
    elif stripped.startswith("location:"):
        loc = stripped.split(":", 1)[1].strip()
    if loc is None:
        continue
    if len(loc) >= 2 and loc[0] == loc[-1] and loc[0] in "\"'":
        loc = loc[1:-1]
    loc = os.path.expanduser(loc)
    if loc:
        print(loc)
        found = True
if not found:
    sys.exit(2)
PY
    py=$?
    [ "$py" = 0 ] || [ "$py" = 2 ] || fail "could not read Colima's mount list at $lima"
    [ "$py" != 2 ] || fail "Colima recorded no mounted path in $lima"
  elif [ "$os" = macos ]; then
    fail "docker at ${endpoint:-unknown} is not Colima, so this rehearsal cannot tell which paths it mounts"
  else
    printf '/\n' >"$COMPOSE_WORK/mounts.txt"
  fi
  shown=""
  under=0
  while IFS= read -r mount || [ -n "$mount" ]; do
    [ -n "$mount" ] || continue
    if [ -d "$mount" ]; then canon=$(cd "$mount" && pwd -P); else canon=$mount; fi
    shown="${shown:+$shown, }$canon"
    case "$dir" in
      "$canon"|"$canon"/*) under=1; break ;;
    esac
  done <"$COMPOSE_WORK/mounts.txt"
  [ "$under" = 1 ] || fail "the throwaway work folder $dir is outside a mounted path ($shown)"
}

# The stub runs on the host. Docker Desktop and a Linux engine answer
# host.docker.internal themselves; Colima's host-gateway is the VM, not the
# Mac, so the turn's model call would fail with a closed connection. The VM
# names the host host.lima.internal; use that address when Colima is the engine.
compose_host_alias() {
  local ip=
  if lima=$(colima_lima_yaml) && command -v colima >/dev/null 2>&1; then
    ip=$(colima ssh -- getent hosts host.lima.internal 2>/dev/null | awk 'NR==1 {print $1}')
  fi
  printf '%s\n' "${ip:-host-gateway}"
}

# Colima bind-mounts the home folder and does not see mktemp's /var/folders.
# The compose project, including the secret file, lives under this repo's
# gitignored target/rehearse. The native run keeps common.sh's WORK.
prepare_compose_work() {
  mkdir -p "$ROOT/target/rehearse" || fail "could not make $ROOT/target/rehearse"
  COMPOSE_WORK=$(mktemp -d "$ROOT/target/rehearse/xlarge-rehearsal.XXXXXXXX") || true
  [ -d "${COMPOSE_WORK:-}" ] || fail "could not make a throwaway work folder under $ROOT/target/rehearse"
  refuse_outside_mount "$COMPOSE_WORK"
}

if [ "$COMPOSE" = 1 ]; then
  [ -f "$HOSTED_COMPOSE" ] ||
    fail "the container run reads the hosted limits: set XLARGE_HOSTED_COMPOSE to the hosted compose file, or COMPOSE=0"
  docker version >/dev/null 2>&1 || fail "no Docker here: COMPOSE=0 skips the container run"
  endpoint=$(docker context inspect --format '{{.Endpoints.docker.Host}}' 2>/dev/null || true)
  case "$endpoint" in
    unix://*) ;;
    *) fail "docker context is ${endpoint:-unknown}; this rehearsal only talks to a local socket" ;;
  esac
  prepare_compose_work
  COMPOSE_HOST_ALIAS=$(compose_host_alias)
  docker image inspect surrealdb/surrealdb:v4.1.5@sha256:e6be8b4861a993cf2a6214723540c090716efb95c205e8be10904d56327467dc >/dev/null 2>&1 ||
    fail "surrealdb/surrealdb:v4.1.5@sha256:e6be8b4861a993cf2a6214723540c090716efb95c205e8be10904d56327467dc is not present locally; this rehearsal does not pull it"
  docker image inspect debian:trixie-slim >/dev/null 2>&1 ||
    fail "debian:trixie-slim is not present locally; this rehearsal does not pull it"
  rustup target list --installed 2>/dev/null | grep -q '^aarch64-unknown-linux-musl$' ||
    fail "the aarch64-unknown-linux-musl target is not installed; this rehearsal does not download one"
  command -v cargo-zigbuild >/dev/null 2>&1 || fail "cargo zigbuild is not installed"
  DB_LIMIT=$(hosted_field database mem_limit)
  SERVER_LIMIT=$(hosted_field xlarge-hosted-server mem_limit)
  BACKUP_LIMIT=$(hosted_field backup mem_limit)
  [ -n "$DB_LIMIT" ] && [ -n "$SERVER_LIMIT" ] && [ -n "$BACKUP_LIMIT" ] ||
    fail "could not read hosted mem_limit values"
  say "throwaway limits from $HOSTED_COMPOSE: database $DB_LIMIT, server $SERVER_LIMIT, backup $BACKUP_LIMIT (host alias $COMPOSE_HOST_ALIAS)"
fi

# RSS and the server's pid. `ps` is what the spec names. A sandbox on this
# Mac answers `ps` with "Operation not permitted"; libproc's resident size is
# the same count, in bytes, which `ps -o rss=` prints as KiB.
cat >"$WORK/rss.py" <<'PY'
import ctypes
import ctypes.util
import sys

libc = ctypes.CDLL(ctypes.util.find_library("c"), use_errno=True)
PROC_ALL_PIDS = 1
PROC_PIDTBSDINFO = 3
PROC_PIDTASKINFO = 4
MAXCOMLEN = 16


class ProcBsdInfo(ctypes.Structure):
    _fields_ = [
        ("pbi_flags", ctypes.c_uint32),
        ("pbi_status", ctypes.c_uint32),
        ("pbi_xstatus", ctypes.c_uint32),
        ("pbi_pid", ctypes.c_uint32),
        ("pbi_ppid", ctypes.c_uint32),
        ("pbi_uid", ctypes.c_uint32),
        ("pbi_gid", ctypes.c_uint32),
        ("pbi_ruid", ctypes.c_uint32),
        ("pbi_rgid", ctypes.c_uint32),
        ("pbi_svuid", ctypes.c_uint32),
        ("pbi_svgid", ctypes.c_uint32),
        ("reserved", ctypes.c_uint32),
        ("pbi_comm", ctypes.c_char * MAXCOMLEN),
        ("pbi_name", ctypes.c_char * (2 * MAXCOMLEN)),
        ("pbi_nfiles", ctypes.c_uint32),
        ("pbi_pgid", ctypes.c_uint32),
        ("pbi_pjobc", ctypes.c_uint32),
        ("e_tdev", ctypes.c_uint32),
        ("e_tpgid", ctypes.c_uint32),
        ("pbi_nice", ctypes.c_int32),
        ("pbi_start_tvsec", ctypes.c_uint64),
        ("pbi_start_tvusec", ctypes.c_uint64),
    ]


class ProcTaskInfo(ctypes.Structure):
    _fields_ = [
        ("pti_virtual_size", ctypes.c_uint64),
        ("pti_resident_size", ctypes.c_uint64),
        ("pti_total_user", ctypes.c_uint64),
        ("pti_total_system", ctypes.c_uint64),
        ("pti_threads_user", ctypes.c_uint64),
        ("pti_threads_system", ctypes.c_uint64),
        ("pti_policy", ctypes.c_int32),
        ("pti_faults", ctypes.c_int32),
        ("pti_pageins", ctypes.c_int32),
        ("pti_cow_faults", ctypes.c_int32),
        ("pti_messages_sent", ctypes.c_int32),
        ("pti_messages_received", ctypes.c_int32),
        ("pti_syscalls_mach", ctypes.c_int32),
        ("pti_syscalls_unix", ctypes.c_int32),
        ("pti_csw", ctypes.c_int32),
        ("pti_threadnum", ctypes.c_int32),
        ("pti_numrunning", ctypes.c_int32),
        ("pti_priority", ctypes.c_int32),
    ]


def pids():
    size = libc.proc_listpids(PROC_ALL_PIDS, 0, None, 0)
    buf = ctypes.create_string_buffer(max(size, 4))
    got = libc.proc_listpids(PROC_ALL_PIDS, 0, buf, len(buf))
    count = max(got, 0) // ctypes.sizeof(ctypes.c_int)
    return [pid for pid in ctypes.cast(buf, ctypes.POINTER(ctypes.c_int))[:count] if pid > 0]


def rss_mib(pid):
    task = ProcTaskInfo()
    wrote = libc.proc_pidinfo(pid, PROC_PIDTASKINFO, 0, ctypes.byref(task), ctypes.sizeof(task))
    if wrote <= 0 or task.pti_resident_size <= 0:
        return None
    # ps -o rss= is KiB. One decimal MiB, the same rounding the ps path uses.
    return round(task.pti_resident_size / 1024 / 1024, 1)


def child(ppid, needle):
    for pid in pids():
        info = ProcBsdInfo()
        wrote = libc.proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, ctypes.byref(info), ctypes.sizeof(info))
        if wrote <= 0 or info.pbi_ppid != ppid:
            continue
        path = ctypes.create_string_buffer(4096)
        libc.proc_pidpath(pid, path, len(path))
        text = info.pbi_comm.decode(errors="replace") + " " + path.value.decode(errors="replace")
        if needle in text:
            return pid
    return None


def main():
    if sys.argv[1] == "rss":
        value = rss_mib(int(sys.argv[2]))
        if value is None:
            sys.exit(1)
        print(value)
        return
    if sys.argv[1] == "child":
        found = child(int(sys.argv[2]), sys.argv[3])
        if found is None:
            sys.exit(1)
        print(found)
        return
    sys.exit(2)


if __name__ == "__main__":
    main()
PY

# The stub. The first call asks for help.search. The second, once the tool
# has answered, waits until the hold file is gone, which is the open turn.
cat >"$WORK/stub.py" <<'PY'
import json, os, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

hold = os.environ["HOLD"]
count = os.environ["COUNT"]
log_path = os.environ["STUB_LOG"]
cap = float(os.environ["CAP"])
lock = threading.Lock()

def write_count(n):
    tmp = count + ".tmp"
    with open(tmp, "w") as handle:
        handle.write(str(n))
    os.replace(tmp, count)

def note(line):
    with open(log_path, "a") as handle:
        handle.write(line + "\n")

def tool_reply():
    return {
        "id": "chatcmpl-1", "object": "chat.completion", "created": 1, "model": "stub",
        "choices": [{"index": 0, "finish_reason": "tool_calls",
            "message": {"role": "assistant", "content": None, "tool_calls": [{
                "id": "call_help_1", "type": "function",
                "function": {"name": "help__search", "arguments": "{\"query\":\"report\"}"},
            }]}}],
        "usage": {"prompt_tokens": 30, "completion_tokens": 9, "total_tokens": 39},
    }

def stop_reply():
    return {
        "id": "chatcmpl-2", "object": "chat.completion", "created": 1, "model": "stub",
        "choices": [{"index": 0, "finish_reason": "stop",
            "message": {"role": "assistant", "content": "See the help."}}],
        "usage": {"prompt_tokens": 40, "completion_tokens": 6, "total_tokens": 46},
    }

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length).decode("utf-8", "replace")
        waiting = '"role":"tool"' in body or '"role": "tool"' in body
        if waiting:
            with lock:
                current = 0
                try:
                    current = int(open(count).read().strip() or "0")
                except (OSError, ValueError):
                    current = 0
                write_count(current + 1)
            note("wait")
            started = time.time()
            while os.path.exists(hold) and time.time() - started < cap:
                time.sleep(0.2)
            reply = stop_reply()
        else:
            note("call help" if "help__search" in body else "call other")
            reply = tool_reply()
        data = json.dumps(reply).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, fmt, *args):
        return

ThreadingHTTPServer.allow_reuse_address = True
bind = os.environ.get("BIND", "127.0.0.1")
ThreadingHTTPServer((bind, int(os.environ["PORT"])), Handler).serve_forever()
PY

# The load. Progress on stderr, one JSON object in the file it is given.
cat >"$WORK/load.py" <<'PY'
import http.client
import json
import os
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

# Hundreds of threads at the default stack would swap the machine and the
# RSS we are here to measure would be the driver's, not the server's.
threading.stack_size(256 * 1024)

port = None
domain = None
seconds = None
hold_path = None
count_path = None
password = None
sample_mode = "process"
server_pid = None
db_pid = None
docker_server = None
docker_db = None
errors = []
error_lock = threading.Lock()
stop = threading.Event()
# What the load actually opened, counted as it opens rather than only from
# workspaces that got all the way to the bell. A server killed mid-open still
# leaves the load it carried on the record.
load_counts = {"screens": 0, "follows": 0, "bells": 0}
load_lock = threading.Lock()
# Spec 176's step sample: the load opens one workspace a part at a time, so
# the RSS between the steps names what each part costs. An N above one opens
# workspaces at once and its steps interleave; only N = 1 is read per part.
steps_path = ""
steps_lock = threading.Lock()


def step(label):
    if not steps_path or sample_mode != "process":
        return
    time.sleep(0.25)
    server = rss_process(server_pid)
    database = rss_process(db_pid)
    try:
        out = subprocess.check_output(
            ["lsof", "-nP", "-a", "-p", str(server_pid), "-iTCP", "-sTCP:ESTABLISHED"],
            text=True, stderr=subprocess.DEVNULL,
        )
        connections = max(len(out.splitlines()) - 1, 0)
    except (subprocess.CalledProcessError, OSError, ValueError):
        connections = None
    held = debug_memory()
    line = {
        "step": label,
        "server_mb": server,
        "database_mb": database,
        "connections": connections,
        "allocator_held": None if not isinstance(held, dict) else held.get("allocator_held"),
        "pooled": None if not isinstance(held, dict) else held.get("pooled"),
        "counted": None if not isinstance(held, dict) else held.get("counted"),
    }
    with steps_lock:
        with open(steps_path, "a") as handle:
            handle.write(json.dumps(line) + "\n")
    print("STEP " + json.dumps(line), file=sys.stderr)


def count_load(key):
    with load_lock:
        load_counts[key] += 1


def complain(text):
    with error_lock:
        errors.append(text)
    print(text, file=sys.stderr)


def rss_process(pid):
    # ps is the spec's sampler. When this sandbox refuses it, the same
    # resident size is read through libproc (rss.py).
    try:
        out = subprocess.check_output(
            ["ps", "-o", "rss=", "-p", str(pid)], text=True, stderr=subprocess.DEVNULL
        ).strip()
        if out:
            return round(int(out.split()[0]) / 1024, 1)
    except (subprocess.CalledProcessError, OSError, ValueError):
        pass
    script = os.environ.get("RSS_PY")
    if not script:
        return None
    try:
        out = subprocess.check_output(["python3", script, "rss", str(pid)], text=True).strip()
    except (subprocess.CalledProcessError, OSError, ValueError):
        return None
    if not out:
        return None
    return float(out)


def parse_mem(text):
    used = text.split("/")[0].strip().replace(" ", "")
    split = 0
    while split < len(used) and (used[split].isdigit() or used[split] == "."):
        split += 1
    value = float(used[:split])
    unit = used[split:].lower()
    if unit.startswith("g"):
        return round(value * 1024, 1)
    if unit.startswith("k"):
        return round(value / 1024, 1)
    if unit.startswith("b"):
        return round(value / (1024 * 1024), 1)
    return round(value, 1)


def rss_docker(name):
    out = subprocess.check_output(
        ["docker", "stats", "--no-stream", "--format", "{{.MemUsage}}", name],
        text=True,
    ).strip()
    return parse_mem(out)


def sample():
    try:
        if sample_mode == "docker":
            return rss_docker(docker_server), rss_docker(docker_db)
        return rss_process(server_pid), rss_process(db_pid)
    except (subprocess.CalledProcessError, OSError, ValueError, IndexError):
        return None, None


monitor_stop = threading.Event()
monitor_peak = {"server": None, "database": None}


def remember(side, value):
    if value is None:
        return
    current = monitor_peak[side]
    if current is None or value > current:
        monitor_peak[side] = value


def monitor():
    # The opening of N workspaces is where a cap smaller than the load is
    # first reached, and the old driver took its first sample only after
    # every stream was held. Sampling across the whole run leaves the peak
    # on the record even when the server dies before that point.
    while not monitor_stop.is_set():
        server, database = sample()
        remember("server", server)
        remember("database", database)
        monitor_stop.wait(0.5)


def debug_memory():
    # Local-only read: loopback, or XLARGE_DEBUG_MEMORY=on in the throwaway
    # compose. Sampled at after-idle next to RSS (spec 151).
    try:
        request = urllib.request.Request(
            "http://127.0.0.1:%s/debug/memory" % port,
            headers={"host": "127.0.0.1"},
        )
        with urllib.request.urlopen(request, timeout=5) as response:
            body = json.loads(response.read().decode())
    except (
        urllib.error.URLError,
        urllib.error.HTTPError,
        TimeoutError,
        json.JSONDecodeError,
        OSError,
        ValueError,
    ):
        return None
    if not isinstance(body, dict):
        return None
    return body


def alive():
    server, database = sample()
    return server is not None and database is not None


def person_address(index, person):
    # Three documentation networks, one address per person. A release build
    # refuses the testing guard, and every request from this machine would
    # otherwise be one caller: 300 ordinary requests a minute (spec 169).
    slot = (index - 1) * 3 + {"owner": 1, "checker": 2, "approver": 3}[person] - 1
    nets = ("192.0.2.", "198.51.100.", "203.0.113.")
    return nets[slot // 254] + str(slot % 254 + 1)


def call(host, token, action, context, timeout=60, address=None):
    headers = {"content-type": "application/json", "host": host}
    if address:
        headers["x-forwarded-for"] = address
    if token:
        headers["authorization"] = "Bearer " + token
    body = json.dumps({"surfaceId": "", "action": action, "context": context}).encode()
    request = urllib.request.Request(
        "http://127.0.0.1:%s/api/v1/action" % port, data=body, headers=headers
    )
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return json.loads(response.read().decode())
    except urllib.error.HTTPError as refused:
        detail = refused.read().decode("utf-8", "replace")[:240]
        raise RuntimeError("%s %s: %s %s" % (host, action, refused.code, detail))


def follow_of(body):
    if not isinstance(body, list):
        return None
    found = None
    for message in body:
        if not isinstance(message, dict):
            continue
        model = message.get("updateDataModel")
        if not isinstance(model, dict):
            continue
        value = model.get("value")
        if not isinstance(value, dict):
            continue
        follow = value.get("_follow")
        if isinstance(follow, dict) and follow.get("record") and follow.get("read"):
            found = (follow["record"], follow["read"])
    return found


def hold_stream(host, path, label, address):
    def run():
        # The handshake waits; the read does not. Two seconds was the whole
        # connection, and at fifty workspaces that timed the follow out before
        # the server had drawn it, which skipped the burst.
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=120)
        try:
            conn.request(
                "GET",
                path,
                headers={
                    "Host": host,
                    "Accept": "text/event-stream",
                    "X-Forwarded-For": address,
                },
            )
            response = conn.getresponse()
            if conn.sock is not None:
                conn.sock.settimeout(2)
            if response.status != 200:
                detail = response.read(240).decode("utf-8", "replace")
                complain("%s %s: %s %s" % (host, label, response.status, detail))
                return
            while not stop.is_set():
                try:
                    if not response.read(1):
                        break
                except (socket.timeout, TimeoutError):
                    continue
                except Exception:
                    break
        except Exception as exc:
            if not stop.is_set():
                complain("%s %s: %s" % (host, label, exc))
        finally:
            conn.close()

    thread = threading.Thread(target=run)
    thread.start()
    return thread


def open_workspace(index):
    key = "w%04d" % index
    host = "%s.%s" % (key, domain)
    addresses = {
        "owner": person_address(index, "owner"),
        "checker": person_address(index, "checker"),
        "approver": person_address(index, "approver"),
    }
    owner = call(
        host, None, "auth.sign_in",
        {"email": "owner@example.com", "password": password},
        address=addresses["owner"],
    )
    checker = call(
        host, None, "auth.sign_in",
        {"email": "checker@example.com", "password": password},
        address=addresses["checker"],
    )
    approver = call(
        host, None, "auth.sign_in",
        {"email": "approver@example.com", "password": password},
        address=addresses["approver"],
    )
    tokens = {
        "owner": owner["token"],
        "checker": checker["token"],
        "approver": approver["token"],
    }
    step("signed_in " + key)
    listed = call(host, tokens["owner"], "lab_samples.list", {}, address=addresses["owner"])
    rows = listed.get("rows") if isinstance(listed, dict) else None
    if not rows:
        raise RuntimeError("%s listed no samples" % key)
    sample_id = rows[0].get("id")
    if not isinstance(sample_id, str):
        raise RuntimeError("%s sample row has no string id (%s)" % (key, list(rows[0])[:8]))
    screens = {
        "owner": ("screen:lab_samples.sample", {"id": sample_id}, True),
        "checker": ("screen:partners.list", {}, False),
        "approver": ("screen:lab_results.list", {}, False),
    }
    streams = []
    follows = 0
    opened = 0
    for person, (action, context, required) in screens.items():
        body = call(host, tokens[person], action, context, address=addresses[person])
        if not isinstance(body, list):
            raise RuntimeError("%s %s did not draw a screen" % (key, action))
        opened += 1
        count_load("screens")
        step("screen %s %s" % (key, person))
        follow = follow_of(body)
        if follow is None and required:
            raise RuntimeError("%s sample card did not ask to be followed" % key)
        if follow is not None:
            ticket = call(host, tokens[person], "notify.ticket", {}, address=addresses[person])
            if not isinstance(ticket, dict) or not ticket.get("ticket"):
                raise RuntimeError("%s follow ticket missing" % key)
            query = urllib.parse.urlencode(
                {"record": follow[0], "read": follow[1], "ticket": ticket["ticket"]}
            )
            streams.append(hold_stream(host, "/api/v1/follow?" + query, "follow", addresses[person]))
            follows += 1
            count_load("follows")
            step("follow " + key)
    ticket = call(host, tokens["checker"], "notify.ticket", {}, address=addresses["checker"])
    if not isinstance(ticket, dict) or not ticket.get("ticket"):
        raise RuntimeError("%s bell ticket missing" % key)
    streams.append(
        hold_stream(
            host,
            "/api/v1/events?ticket=" + urllib.parse.quote(ticket["ticket"]),
            "bell",
            addresses["checker"],
        )
    )
    count_load("bells")
    step("bell " + key)
    call(
        host, tokens["owner"], "agents.set_model",
        {"place": "local", "endpoint": "stub", "model": "stub"},
        address=addresses["owner"],
    )
    call(
        host, tokens["owner"], "agents.lend", {"rights": "agents.reading"},
        address=addresses["owner"],
    )
    step("before_turn " + key)
    return {
        "key": key, "host": host, "tokens": tokens, "addresses": addresses,
        "streams": streams, "follows": follows, "opened": opened,
    }


def burst(host, token, action, key, person, counts, address):
    try:
        call(host, token, "partners.create", {"name": "%s note %s" % (key, person)}, address=address)
        with counts["lock"]:
            counts["writes"] += 1
    except Exception as exc:
        complain(str(exc))
        return
    deadline = time.time() + seconds
    while time.time() < deadline and not stop.is_set():
        try:
            call(host, token, action, {}, timeout=30, address=address)
            with counts["lock"]:
                counts["lists"] += 1
        except RuntimeError as exc:
            # The door's own rate limit is the product pushing back, not a
            # failed rehearsal. Wait out the second it names and keep listing.
            if "rate.limited" in str(exc) or "door.too_many_requests" in str(exc):
                time.sleep(0.5)
                continue
            complain(str(exc))
            time.sleep(0.2)
        except Exception as exc:
            complain(str(exc))
            time.sleep(0.2)


def main():
    global port, domain, seconds, hold_path, count_path, password
    global sample_mode, server_pid, db_pid, docker_server, docker_db
    global steps_path
    args = sys.argv[1:]
    port = int(args[0])
    domain = args[1]
    n = int(args[2])
    seconds = int(args[3])
    hold_path = args[4]
    count_path = args[5]
    password = args[6]
    out_path = args[7]
    sample_mode = args[8]
    server_pid = args[9]
    db_pid = args[10]
    docker_server = args[11]
    docker_db = args[12]
    steps_path = args[14] if len(args) > 14 else ""
    if steps_path:
        open(steps_path, "w").close()

    idle_held = debug_memory()
    step("idle_after_seed")
    watch = threading.Thread(target=monitor)
    watch.start()

    states = [None] * n
    open_threads = []

    def open_one(index):
        try:
            states[index] = open_workspace(index + 1)
        except Exception as exc:
            complain(str(exc))

    for index in range(n):
        thread = threading.Thread(target=open_one, args=(index,))
        thread.start()
        open_threads.append(thread)
    for thread in open_threads:
        thread.join()

    ready = [state for state in states if state is not None]
    follows = load_counts["follows"]
    bells = load_counts["bells"]
    screens = load_counts["screens"]
    print("opened %s/%s workspaces, %s screens, %s follows, %s bells" % (
        len(ready), n, screens, follows, bells), file=sys.stderr)

    answers = []
    ask_threads = []
    if len(ready) == n and not errors:
        open(count_path, "w").write("0")
        if not os.path.exists(hold_path):
            open(hold_path, "w").close()

        def ask(state):
            try:
                body = call(
                    state["host"], state["tokens"]["owner"], "agents.ask",
                    {"words": "How do I print a report?", "rights": "agents.reading", "lang": "en"},
                    timeout=150,
                    address=state["addresses"]["owner"],
                )
                answers.append(body)
            except Exception as exc:
                complain(str(exc))

        for state in ready:
            thread = threading.Thread(target=ask, args=(state,))
            thread.start()
            ask_threads.append(thread)
        waited = 0.0
        while waited < 70:
            try:
                held = int(open(count_path).read().strip() or "0")
            except (OSError, ValueError):
                held = 0
            if held >= n:
                break
            time.sleep(0.25)
            waited += 0.25
        print("turns waiting on the stub: %s" % held, file=sys.stderr)
        step("turns_held")

    streams_server, streams_db = sample()
    counts = {"writes": 0, "lists": 0, "lock": threading.Lock()}
    burst_threads = []
    if len(ready) == n and not errors:
        lists = {"owner": "lab_samples.list", "checker": "partners.list", "approver": "lab_results.worklist"}
        for state in ready:
            for person, action in lists.items():
                thread = threading.Thread(
                    target=burst,
                    args=(
                        state["host"], state["tokens"][person], action, state["key"], person,
                        counts, state["addresses"][person],
                    ),
                )
                thread.start()
                burst_threads.append(thread)
    peak_server, peak_db = streams_server, streams_db
    killed = not alive()
    deadline = time.time() + seconds
    while time.time() < deadline:
        server, database = sample()
        if server is None or database is None:
            killed = True
            break
        peak_server = server if peak_server is None else max(peak_server, server)
        peak_db = database if peak_db is None else max(peak_db, database)
        time.sleep(0.25)
    for thread in burst_threads:
        thread.join()
    if os.path.exists(hold_path):
        os.remove(hold_path)
    # The stub answers once the hold file is gone, and the first ask still
    # builds the help index after that. A turn in flight is not idle (spec
    # 154), so the idle clock starts only after every ask has answered.
    for thread in ask_threads:
        thread.join()
    print("asks finished", file=sys.stderr)
    monitor_stop.set()
    watch.join(timeout=5)
    if monitor_peak["server"] is not None:
        peak_server = monitor_peak["server"] if peak_server is None else max(
            peak_server, monitor_peak["server"])
    if monitor_peak["database"] is not None:
        peak_db = monitor_peak["database"] if peak_db is None else max(
            peak_db, monitor_peak["database"])
    stop.set()
    for state in ready:
        for thread in state["streams"]:
            thread.join(timeout=5)
    time.sleep(2)
    after_server, after_db = sample()
    step("streams_closed")
    if after_server is None or after_db is None:
        killed = True
    idle_wait = int(args[13]) if len(args) > 13 and args[13] else 0
    after_idle_server, after_idle_db = None, None
    held = None
    if idle_wait > 0 and not killed:
        print("waiting %ss for idle workspaces to let go" % idle_wait, file=sys.stderr)
        left = idle_wait
        while left > 0:
            chunk = 20 if left > 20 else left
            time.sleep(chunk)
            left -= chunk
            server, database = sample()
            print(
                "idle wait: %ss left server %s db %s" % (left, server, database),
                file=sys.stderr,
            )
        after_idle_server, after_idle_db = sample()
        held = debug_memory()
        step("after_idle")
        if after_idle_server is None or after_idle_db is None:
            killed = True

    help_search = 0
    for body in answers:
        if not isinstance(body, dict):
            continue
        for item in body.get("steps") or []:
            if isinstance(item, dict) and item.get("action") == "help.search":
                help_search += 1
                break
    try:
        turns = int(open(count_path).read().strip() or "0")
    except (OSError, ValueError):
        turns = 0
    result = {
        "n": n,
        "server": {
            "streams_mb": streams_server,
            "peak_mb": peak_server,
            "after_mb": after_server,
            "after_idle_mb": after_idle_server,
        },
        "database": {
            "streams_mb": streams_db,
            "peak_mb": peak_db,
            "after_mb": after_db,
            "after_idle_mb": after_idle_db,
        },
        "turns_open": turns,
        "follows_open": follows,
        "bells_open": bells,
        "screens_open": screens,
        "writes": counts["writes"],
        "lists": counts["lists"],
        "help_search": help_search,
        "killed": killed,
        "errors": errors[:8],
        "allocator_held": None if not isinstance(held, dict) else held.get("allocator_held"),
        "pooled": None if not isinstance(held, dict) else held.get("pooled"),
        "counted": None if not isinstance(held, dict) else held.get("counted"),
        "idle_allocator_held": None if not isinstance(idle_held, dict) else idle_held.get("allocator_held"),
        "idle_pooled": None if not isinstance(idle_held, dict) else idle_held.get("pooled"),
        "idle_counted": None if not isinstance(idle_held, dict) else idle_held.get("counted"),
    }
    with open(out_path, "w") as handle:
        json.dump(result, handle)
    print(json.dumps(result), file=sys.stderr)
    ok = (
        not errors
        and not killed
        and turns >= n
        and follows >= n
        and bells == n
        and screens == 3 * n
        and help_search >= n
        and counts["writes"] == 3 * n
        and counts["lists"] >= n
    )
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
PY

start_stub() {
  local bind=$1
  if [ -n "${STUB_PID:-}" ]; then
    kill "$STUB_PID" 2>/dev/null || true
    wait "$STUB_PID" 2>/dev/null || true
    STUB_PID=
  fi
  : >"$WORK/stub.log"
  echo 0 >"$WORK/count"
  : >"$WORK/hold"
  BIND="$bind" PORT="$STUB_PORT" HOLD="$WORK/hold" COUNT="$WORK/count" \
    CAP="$STUB_CAP" STUB_LOG="$WORK/stub.log" \
    python3 "$WORK/stub.py" >>"$WORK/stub.log" 2>&1 &
  STUB_PID=$!
  disown "$STUB_PID" 2>/dev/null || true
  local _try
  for _try in $(seq 1 50); do
    kill -0 "$STUB_PID" 2>/dev/null || fail "the stub stopped: $(tail -5 "$WORK/stub.log")"
    python3 -c 'import socket,sys; s=socket.create_connection(("127.0.0.1", int(sys.argv[1])), 1); s.close()' \
      "$STUB_PORT" 2>/dev/null && return 0
    sleep 0.1
  done
  fail "the stub did not listen on $STUB_PORT"
}

rss_of() {
  local kb
  kb=$(ps -o rss= -p "$1" 2>/dev/null | awk '{print $1}')
  if [ -n "$kb" ]; then
    awk -v k="$kb" 'BEGIN {printf "%.1f", k/1024}'
    return 0
  fi
  python3 "$WORK/rss.py" rss "$1"
}

# The xlarge under /usr/bin/time. time writes its peak when that child exits,
# so the child is killed and time itself is waited for.
server_child() {
  # The command is `xlarge --db … serve`, so the two words are not adjacent.
  local child
  child=$(ps -ax -o pid=,ppid=,command= 2>/dev/null | awk -v p="$TIME_PID" '$2==p && /xlarge/ { print $1; exit }')
  if [ -n "$child" ]; then
    printf '%s\n' "$child"
    return 0
  fi
  python3 "$WORK/rss.py" child "$TIME_PID" xlarge
}

wait_for_health() {
  local pid=$1 tries=$2 _try
  for _try in $(seq 1 "$tries"); do
    curl -sf "http://127.0.0.1:$PORT/health" >/dev/null && return 0
    kill -0 "$pid" 2>/dev/null || fail "the server stopped as it started: $(tail -8 "$WORK/time.out")"
    sleep 0.5
  done
  fail "the server did not start: $(tail -8 "$WORK/time.out")"
}

stop_pid() {
  local pid=$1 _try
  kill "$pid" 2>/dev/null || true
  for _try in $(seq 1 50); do
    kill -0 "$pid" 2>/dev/null || return 0
    sleep 0.2
  done
  kill -9 "$pid" 2>/dev/null || true
}

stop_database() {
  [ -n "${DB_PID:-}" ] || return 0
  stop_pid "$DB_PID"
  wait "$DB_PID" 2>/dev/null || true
  DB_PID=
  local _try
  for _try in $(seq 1 50); do
    curl -sf "http://127.0.0.1:$DB_PORT/health" >/dev/null 2>&1 || return 0
    sleep 0.2
  done
  fail "the database on $DB_PORT is still answering"
}

# One Mac size. Appends one JSON object to $WORK/runs.jsonl.
run_mac() {
  local n=$1 tries child idle_server idle_db time_peak py
  say "$n workspaces on the host ($STORAGE, $PROFILE)"
  rm -rf "$WORK/db" "$WORK/files"
  mkdir -p "$WORK/files"
  start_database
  DB_PID=${PIDS[${#PIDS[@]}-1]}
  local key email
  # macOS's seq prints `1 0` for `seq 1 0`, so zero is kept out of the loop
  # rather than trusted to print nothing.
  if [ "$n" -gt 0 ]; then
    for i in $(seq 1 "$n"); do
      key=$(printf 'w%04d' "$i")
      xl admin demo-workspace --kind laboratory --tenant "$key" --owner "$OWNER" >/dev/null ||
        fail "demo-workspace $key: $(tail -5 "$WORK/cli.log")"
      for email in "$OWNER" checker@example.com approver@example.com; do
        xl admin user password --tenant "$key" --email "$email" --password "$PASSWORD" >/dev/null ||
          fail "password $key $email: $(tail -5 "$WORK/cli.log")"
      done
      printf '  seeded %s\n' "$key"
    done
  fi
  : >"$WORK/time.out"
  : >"$WORK/serve.log"
  # Meaning off, and no company model: a local model at the stub holds the turn.
  env \
    -u XLARGE_MEANING_MODEL -u XLARGE_MEANING_URL -u XLARGE_WEB -u XLARGE_TENANT \
    -u XLARGE_COMPANY_MODEL -u XLARGE_COMPANY_MODEL_URL \
    XLARGE_HELPER=on \
    XLARGE_DEBUG_MEMORY=on \
    XLARGE_WORKSPACE_IDLE_SECS="$IDLE_SECS" \
    XLARGE_TRUSTED_PROXY=127.0.0.1 \
    XLARGE_CLIENT_ADDRESS_HEADER=X-Forwarded-For \
    XLARGE_LOCAL_MODELS="stub=openai@http://127.0.0.1:${STUB_PORT}/v1" \
    /usr/bin/time -l "$BIN" --db "$DB" serve --domain "$DOMAIN" --port "$PORT" \
    >"$WORK/serve.log" 2>"$WORK/time.out" &
  TIME_PID=$!
  disown "$TIME_PID" 2>/dev/null || true
  child=
  for _try in $(seq 1 50); do
    child=$(server_child || true)
    [ -n "$child" ] && break
    kill -0 "$TIME_PID" 2>/dev/null || fail "the server stopped as it started: $(tail -8 "$WORK/time.out")"
    sleep 0.1
  done
  [ -n "$child" ] || fail "the server process did not appear: $(tail -8 "$WORK/time.out")"
  SERVER_PID=$child
  PIDS+=("$SERVER_PID")
  # A domain boot migrates every workspace before it listens. Two minutes is
  # not always enough once there are hundreds of them.
  tries=$((240 + n * 4))
  wait_for_health "$SERVER_PID" "$tries"
  sleep 1
  idle_server=$(rss_of "$SERVER_PID")
  idle_db=$(rss_of "$DB_PID")
  [ -n "$idle_server" ] && [ -n "$idle_db" ] || fail "could not read RSS after the seed"
  printf '  idle after seed: server %s MiB, database %s MiB\n' "$idle_server" "$idle_db"
  echo 0 >"$WORK/count"
  : >"$WORK/hold"
  RSS_PY="$WORK/rss.py" python3 "$WORK/load.py" "$PORT" "$DOMAIN" "$n" "$SECONDS_OF_LOAD" \
    "$WORK/hold" "$WORK/count" "$PASSWORD" "$WORK/run.json" process \
    "$SERVER_PID" "$DB_PID" "" "" "$IDLE_WAIT" "$WORK/steps-n$n.jsonl"
  py=$?
  [ -f "$WORK/run.json" ] || fail "the load driver left no result: $(tail -20 "$WORK/serve.log")"
  [ "$py" = 0 ] || PROTOCOL_FAILED=1
  python3 - "$WORK/run.json" "$idle_server" "$idle_db" "$n" \
    "$WORK/steps-n$n.jsonl" <<'PY' >>"$WORK/runs.jsonl"
import json, os, sys
run = json.load(open(sys.argv[1]))
idle_s, idle_d, n = float(sys.argv[2]), float(sys.argv[3]), int(sys.argv[4])
run["where"] = "process"
run["server"]["idle_mb"] = idle_s
run["database"]["idle_mb"] = idle_d
run["n"] = n
steps = []
if os.path.exists(sys.argv[5]):
    for line in open(sys.argv[5]):
        if line.strip():
            steps.append(json.loads(line))
run["steps"] = steps
json.dump(run, sys.stdout)
print()
PY
  stop_pid "$SERVER_PID"
  wait "$TIME_PID" 2>/dev/null || true
  time_peak=$(awk '/maximum resident set size/ { printf "%.1f", $1/1048576; exit }' "$WORK/time.out")
  [ -n "$time_peak" ] || time_peak=null
  python3 - "$WORK/runs.jsonl" "$time_peak" <<'PY'
import json, sys
path, peak = sys.argv[1], sys.argv[2]
lines = open(path).read().splitlines()
run = json.loads(lines[-1])
run["server"]["time_peak_mb"] = None if peak == "null" else float(peak)
lines[-1] = json.dumps(run)
open(path, "w").write("\n".join(lines) + "\n")
PY
  printf '  time -l peak: %s MiB\n' "$time_peak"
  # Tracing goes to the server's stderr, which /usr/bin/time keeps in time.out.
  cp "$WORK/time.out" "/tmp/xlarge-154-n${n}-time.out" 2>/dev/null || true
  cp "$WORK/serve.log" "/tmp/xlarge-154-n${n}-serve.log" 2>/dev/null || true
  grep -E "idle workspaces|unused pages" "$WORK/time.out" "$WORK/serve.log" | tail -20 || true
  if [ "$py" != 0 ]; then
    printf '  load did not open everything; stub log:\n' >&2
    tail -20 "$WORK/stub.log" >&2 || true
    printf '  server log:\n' >&2
    tail -20 "$WORK/time.out" >&2 || true
  fi
  stop_database
}

build_linux() {
  say "linux binary for the throwaway (aarch64 musl, the host's architecture)"
  (cd "$ROOT" && env $(just _build-wait) cargo zigbuild -q --release --bin xlarge-server --target aarch64-unknown-linux-musl) ||
    fail "the linux binary did not build"
  LINUX_BIN="$TARGET/aarch64-unknown-linux-musl/release/xlarge-server"
  [ -x "$LINUX_BIN" ] || fail "no binary at $LINUX_BIN"
}

run_compose_one() {
  local n=$1
  local cache memtable db_pids server_pids backup_pids db_cpu server_cpu backup_cpu
  local key email py whole=0 backup_mb
  say "throwaway compose at N=$n, hosted mem_limits, not the live box"
  build_linux
  cache=$(awk '/SURREAL_SURREALKV_BLOCK_CACHE_CAPACITY:/ { gsub(/"/,"",$2); print $2; exit }' "$HOSTED_COMPOSE")
  memtable=$(awk '/SURREAL_SURREALKV_MAX_MEMTABLE_SIZE:/ { gsub(/"/,"",$2); print $2; exit }' "$HOSTED_COMPOSE")
  db_pids=$(hosted_field database pids_limit)
  server_pids=$(hosted_field xlarge-hosted-server pids_limit)
  backup_pids=$(hosted_field backup pids_limit)
  db_cpu=$(hosted_field database cpu_shares)
  server_cpu=$(hosted_field xlarge-hosted-server cpu_shares)
  backup_cpu=$(hosted_field backup cpu_shares)
  COMPOSE_FILE="$COMPOSE_WORK/compose.yml"
  printf 'SURREAL_USER=root\nSURREAL_PASS=%s\n' "$ROOT_PASS" >"$COMPOSE_WORK/database.env"
  printf '%s' "$ROOT_PASS" >"$COMPOSE_WORK/db_password"
  chmod 600 "$COMPOSE_WORK/database.env"
  # Mounted into containers that run without capabilities, where 0600 is closed
  # even to a root that does not own the file; the folder is mktemp's, 0700.
  chmod 644 "$COMPOSE_WORK/db_password"
  cat >"$COMPOSE_FILE" <<EOF
name: ${PROJECT}
services:
  database:
    image: surrealdb/surrealdb:v4.1.5@sha256:e6be8b4861a993cf2a6214723540c090716efb95c205e8be10904d56327467dc
    container_name: xlarge-151-database
    entrypoint: ["/bin/sh", "-c", "exec /surreal start --bind 0.0.0.0:8000 surrealkv://\$\$HOME/xlarge.db"]
    env_file:
      - ./database.env
    environment:
      SURREAL_SURREALKV_BLOCK_CACHE_CAPACITY: "${cache}"
      SURREAL_SURREALKV_MAX_MEMTABLE_SIZE: "${memtable}"
    volumes:
      - database:/home
    healthcheck:
      test: ["CMD", "/surreal", "is-ready", "--endpoint", "http://localhost:8000"]
      interval: 5s
      timeout: 5s
      retries: 20
    mem_limit: ${DB_LIMIT}
    cpu_shares: ${db_cpu}
    pids_limit: ${db_pids}
    security_opt: ["no-new-privileges:true"]
    cap_drop: [ALL]
    networks: [inside]
  server:
    image: xlarge-151-server:local
    container_name: xlarge-151-server
    depends_on:
      database:
        condition: service_healthy
    entrypoint: ["xlarge-server"]
    command: ["serve", "--domain", "${DOMAIN}", "--port", "3001"]
    environment:
      XLARGE_LISTEN: 0.0.0.0
      XLARGE_DB: ws://database:8000
      XLARGE_NS: yerly
      XLARGE_DB_USER: root
      XLARGE_DB_PASS_FILE: /run/secrets/db_password
      XLARGE_DB_LEVEL: root
      XLARGE_FILES: /srv/xlarge/files
      XLARGE_HELPER: "on"
      XLARGE_DEBUG_MEMORY: "on"
      XLARGE_COMPANY_MODEL: "off"
      XLARGE_CLOUD_MODELS: closed
      XLARGE_LOCAL_MODELS: "stub=openai@http://host.docker.internal:${STUB_PORT}/v1"
      XLARGE_DOMAIN: ${DOMAIN}
      XLARGE_PORT: "3001"
      XLARGE_CLIENT_ADDRESS_HEADER: X-Forwarded-For
      XLARGE_TRUSTED_PROXY: ${COMPOSE_GATEWAY}
    secrets: [db_password]
    extra_hosts:
      - "host.docker.internal:${COMPOSE_HOST_ALIAS}"
    ports:
      - "127.0.0.1:${COMPOSE_PORT}:3001"
    volumes:
      - files:/srv/xlarge/files
    mem_limit: ${SERVER_LIMIT}
    cpu_shares: ${server_cpu}
    pids_limit: ${server_pids}
    security_opt: ["no-new-privileges:true"]
    cap_drop: [ALL]
    networks: [inside]
  backup:
    image: xlarge-151-server:local
    container_name: xlarge-151-backup
    depends_on:
      database:
        condition: service_healthy
    entrypoint: ["/bin/sh", "/usr/local/bin/xlarge-backup"]
    environment:
      XLARGE_DB: ws://database:8000
      XLARGE_NS: yerly
      XLARGE_DB_USER: root
      XLARGE_DB_PASS_FILE: /run/secrets/db_password
      XLARGE_DB_LEVEL: root
      XLARGE_FILES: /srv/xlarge/files
      XLARGE_BACKUPS: /backups
    secrets: [db_password]
    volumes:
      - files:/srv/xlarge/files
      - backups:/backups
    mem_limit: ${BACKUP_LIMIT}
    cpu_shares: ${backup_cpu}
    pids_limit: ${backup_pids}
    security_opt: ["no-new-privileges:true"]
    cap_drop: [ALL]
    networks: [inside]
networks:
  inside:
    ipam:
      config:
        - subnet: ${COMPOSE_SUBNET}
          gateway: ${COMPOSE_GATEWAY}
volumes:
  database:
  files:
  backups:
secrets:
  db_password:
    file: ./db_password
EOF
  rm -rf "$WORK/image"
  mkdir -p "$WORK/image"
  cp "$LINUX_BIN" "$WORK/image/xlarge-server"
  cp "$ROOT/deploy/server/backup.sh" "$WORK/image/backup.sh"
  cat >"$WORK/image/Dockerfile" <<'EOF'
FROM surrealdb/surrealdb:v4.1.5@sha256:e6be8b4861a993cf2a6214723540c090716efb95c205e8be10904d56327467dc AS certs
FROM debian:trixie-slim
# The hosted image installs ca-certificates. The
# local model is plain http, but the server builds one rustls client for it
# (reqwest's rustls-platform-verifier), and a slim image with no trust store
# makes that build fail: agents.provider_failed, kind http. The pinned
# SurrealDB image is already here and carries the same bundle.
COPY --from=certs /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY xlarge-server /usr/local/bin/xlarge-server
COPY backup.sh /usr/local/bin/xlarge-backup
RUN chmod 755 /usr/local/bin/xlarge-server /usr/local/bin/xlarge-backup \
    && mkdir -p /srv/xlarge/files
ENV XLARGE_LISTEN=0.0.0.0
ENTRYPOINT ["xlarge-server"]
EOF
  docker build --pull=false -t xlarge-151-server:local "$WORK/image" >"$WORK/docker-build.log" 2>&1 ||
    fail "the throwaway image did not build: $(tail -8 "$WORK/docker-build.log")"
  docker compose -p "$PROJECT" -f "$COMPOSE_FILE" up -d --pull never database \
    >"$WORK/compose-up.log" 2>&1 ||
    fail "the throwaway database did not start: $(tail -8 "$WORK/compose-up.log")"
  local _try state
  for _try in $(seq 1 60); do
    state=$(docker inspect -f '{{.State.Health.Status}}' xlarge-151-database 2>/dev/null || true)
    [ "$state" = healthy ] && break
    sleep 2
  done
  [ "$state" = healthy ] || fail "the throwaway database did not become healthy ($state)"
  for i in $(seq 1 "$n"); do
    key=$(printf 'w%04d' "$i")
    docker compose -p "$PROJECT" -f "$COMPOSE_FILE" run --rm --no-deps -T \
      -e XLARGE_HELPER=off -e XLARGE_LOCAL_MODELS= server \
      admin demo-workspace --kind laboratory --tenant "$key" --owner "$OWNER" >"$WORK/seed.log" 2>&1 ||
      fail "container demo-workspace $key: $(tail -8 "$WORK/seed.log")"
    for email in "$OWNER" checker@example.com approver@example.com; do
      docker compose -p "$PROJECT" -f "$COMPOSE_FILE" run --rm --no-deps -T \
        -e XLARGE_HELPER=off -e XLARGE_LOCAL_MODELS= server \
        admin user password --tenant "$key" --email "$email" --password "$PASSWORD" \
        >>"$WORK/seed.log" 2>&1 ||
        fail "container password $key $email: $(tail -8 "$WORK/seed.log")"
    done
    printf '  seeded %s in the throwaway\n' "$key"
  done
  start_stub 0.0.0.0
  docker compose -p "$PROJECT" -f "$COMPOSE_FILE" up -d --pull never server \
    >>"$WORK/compose-up.log" 2>&1 ||
    fail "the throwaway server did not start: $(tail -8 "$WORK/compose-up.log")"
  for _try in $(seq 1 240); do
    curl -sf "http://127.0.0.1:$COMPOSE_PORT/health" >/dev/null && break
    sleep 1
  done
  curl -sf "http://127.0.0.1:$COMPOSE_PORT/health" >/dev/null ||
    fail "the throwaway server did not answer: $(docker logs xlarge-151-server 2>&1 | tail -12)"
  echo 0 >"$WORK/count"
  : >"$WORK/hold"
  RSS_PY="$WORK/rss.py" python3 "$WORK/load.py" "$COMPOSE_PORT" "$DOMAIN" "$n" "$SECONDS_OF_LOAD" \
    "$WORK/hold" "$WORK/count" "$PASSWORD" "$WORK/compose-run.json" docker \
    0 0 xlarge-151-server xlarge-151-database
  py=$?
  [ -f "$WORK/compose-run.json" ] || fail "the container load left no result"
  [ "$py" = 0 ] || PROTOCOL_FAILED=1
  # What the cgroup did while the load ran: the container's own exit state,
  # kept before the stack is torn down. The 2026-11-07 attempt wrote no
  # container log and no .State, so a dead server looked like a protocol
  # error. OOMKilled and ExitCode are the evidence that was missing.
  docker inspect xlarge-151-server >"$WORK/inspect-server.json" 2>/dev/null || true
  docker inspect xlarge-151-database >"$WORK/inspect-database.json" 2>/dev/null || true
  docker logs xlarge-151-server >"$WORK/server.log" 2>&1 || true
  docker logs xlarge-151-database >"$WORK/database.log" 2>&1 || true
  if [ "$py" != 0 ]; then
    printf '  the load did not open everything; what is left in the container:\n' >&2
    tail -20 "$WORK/stub.log" 2>/dev/null | sed 's/^/    stub: /' >&2 || true
    tail -20 "$WORK/server.log" 2>/dev/null | sed 's/^/    server: /' >&2 || true
    tail -20 "$WORK/database.log" 2>/dev/null | sed 's/^/    database: /' >&2 || true
  fi
  # The backup's first takeout loads the database, so it starts after the
  # server and the database have been sampled. Its RSS is taken once that
  # round has finished and the script is asleep until tomorrow. A round that
  # does not finish is recorded, not a reason to lose the load's numbers.
  if docker compose -p "$PROJECT" -f "$COMPOSE_FILE" up -d --pull never backup \
    >>"$WORK/compose-up.log" 2>&1; then
    # The loop tries once at start and then sleeps a day. If that first round
    # meets the database reattaching, the container is healthy but idle until
    # tomorrow, so the harness asks for one round by hand and keeps the
    # long-lived container for its idle RSS. That is the same takeout the
    # nightly loop runs, not a weaker one.
    for _try in $(seq 1 60); do
      if docker compose -p "$PROJECT" -f "$COMPOSE_FILE" exec -T backup \
        sh -c 'test -f /backups/.whole'; then
        whole=1
        break
      fi
      sleep 2
    done
    if [ "$whole" != 1 ]; then
      printf '  the first backup round was not whole; asking for one round by hand\n' >&2
      docker compose -p "$PROJECT" -f "$COMPOSE_FILE" run --rm --no-deps -T \
        backup once >"$WORK/backup-once.log" 2>&1 || true
      if docker compose -p "$PROJECT" -f "$COMPOSE_FILE" exec -T backup \
        sh -c 'test -f /backups/.whole'; then
        whole=1
      fi
    fi
    [ "$whole" = 1 ] || printf '  the throwaway backup did not finish a round; its number is null\n' >&2
  else
    printf '  the throwaway backup did not start; its number is null\n' >&2
  fi
  docker inspect xlarge-151-backup >"$WORK/inspect-backup.json" 2>/dev/null || true
  docker logs xlarge-151-backup >"$WORK/backup.log" 2>&1 || true
  if [ "$whole" != 1 ]; then
    tail -20 "$WORK/backup.log" 2>/dev/null | sed 's/^/    backup: /' >&2 || true
  fi
  sleep 2
  python3 - "$WORK/compose-run.json" "$DB_LIMIT" "$SERVER_LIMIT" "$BACKUP_LIMIT" \
    "$n" "$whole" "$WORK/inspect-server.json" "$WORK/inspect-database.json" \
    "$WORK/inspect-backup.json" <<'PY' >>"$WORK/compose-runs.jsonl"
import json, os, subprocess, sys

run = json.load(open(sys.argv[1]))
n = int(sys.argv[5])
whole = sys.argv[6] == "1"

def state(path):
    if not os.path.exists(path) or os.path.getsize(path) == 0:
        return {}
    found = json.load(open(path))
    if not isinstance(found, list) or not found:
        return {}
    value = found[0].get("State") or {}
    return {
        "status": value.get("Status"),
        "exit_code": value.get("ExitCode"),
        "oom_killed": bool(value.get("OOMKilled")),
        "error": value.get("Error") or None,
    }

def mb(name):
    try:
        text = subprocess.check_output(
            ["docker", "stats", "--no-stream", "--format", "{{.MemUsage}}", name],
            text=True, stderr=subprocess.DEVNULL,
        ).strip().split("/")[0].strip().replace(" ", "")
        split = 0
        while split < len(text) and (text[split].isdigit() or text[split] == "."):
            split += 1
        value = float(text[:split])
        unit = text[split:].lower()
        if unit.startswith("g"):
            return round(value * 1024, 1)
        if unit.startswith("k"):
            return round(value / 1024, 1)
        return round(value, 1)
    except (subprocess.CalledProcessError, OSError, ValueError, IndexError):
        return None

server_state = state(sys.argv[7])
database_state = state(sys.argv[8])
backup_state = state(sys.argv[9])
json.dump({
    "n": n,
    "where": "compose",
    "arch": "aarch64",
    "mem_limit": {"database": sys.argv[2], "server": sys.argv[3], "backup": sys.argv[4]},
    "server_streams_mb": run["server"]["streams_mb"],
    "server_peak_mb": run["server"]["peak_mb"],
    "server_after_mb": run["server"]["after_mb"],
    "database_streams_mb": run["database"]["streams_mb"],
    "database_peak_mb": run["database"]["peak_mb"],
    "database_after_mb": run["database"]["after_mb"],
    "backup_idle_mb": mb("xlarge-151-backup"),
    "backup_whole": whole,
    "turns_open": run["turns_open"],
    "follows_open": run["follows_open"],
    "bells_open": run["bells_open"],
    "screens_open": run["screens_open"],
    "writes": run["writes"],
    "lists": run["lists"],
    "help_search": run["help_search"],
    "killed": run["killed"] or server_state.get("oom_killed", False),
    "server_state": server_state,
    "database_state": database_state,
    "backup_state": backup_state,
    "errors": run["errors"],
    "note": "hosted mem_limits, linux arm64 on the host, not the server's amd64. No edge, no meaning network, no company door. Backup RSS is after the first takeout, during the night sleep; null when that round did not finish. server_state is the container's State at the end of the load (OOMKilled and ExitCode say whether the cap killed it).",
}, sys.stdout)
print()
PY
  docker compose -p "$PROJECT" -f "$COMPOSE_FILE" down -v >/dev/null 2>&1 || true
  COMPOSE_FILE=
  : >"$WORK/seed.log"
}

# One throwaway stack per size, each from an empty volume: the same hosted
# mem_limit values, the same load. The live box is never contacted.
run_compose() {
  local n
  : >"$WORK/compose-runs.jsonl"
  for n in "${COMPOSE_SIZES[@]}"; do
    run_compose_one "$n"
  done
  python3 - "$WORK/compose-runs.jsonl" "$WORK/compose.json" <<'PY'
import json, sys
runs = [json.loads(line) for line in open(sys.argv[1]) if line.strip()]
with open(sys.argv[2], "w") as handle:
    json.dump(runs[0] if len(runs) == 1 else runs, handle)
    handle.write("\n")
PY
}

write_report() {
  mkdir -p "$(dirname "$OUT")"
  local compose_json=null
  [ -f "$WORK/compose.json" ] && compose_json=$(cat "$WORK/compose.json")
  python3 - "$WORK/runs.jsonl" "$OUT" "$DATE" "$MACHINE" "$os" "$arch" "$cpus" \
    "$STORAGE" "$PROFILE" "$SURREAL_VERSION" "$SECONDS_OF_LOAD" "$compose_json" \
    "$IDLE_SECS" "$ALLOCATOR" <<'PY'
import json, sys
lines = [json.loads(line) for line in open(sys.argv[1]) if line.strip()]
out, date, machine, os_name, arch, cpus = sys.argv[2:8]
storage, profile, surreal, seconds, compose_raw, idle_secs, allocator = sys.argv[8:15]
compose = json.loads(compose_raw)

def slope(xs, ys):
    n = len(xs)
    if n < 2:
        return None
    sx, sy = sum(xs), sum(ys)
    sxx = sum(x * x for x in xs)
    sxy = sum(x * y for x, y in zip(xs, ys))
    den = n * sxx - sx * sx
    if den == 0:
        return None
    b = (n * sxy - sx * sy) / den
    a = (sy - b * sx) / n
    return a, b

def cross(xs, ys, limit):
    found = slope(xs, ys)
    if found is None:
        return None
    a, b = found
    if b <= 0.05:
        return ("flat", b, None)
    n = (limit - a) / b
    return ("line", b, n)

xs = [row["n"] for row in lines]
candidates = []
for label, key_side, field, limit in (
    ("hosted-server 1280 MiB", "server", "streams_mb", 1280),
    ("hosted-server 1280 MiB", "server", "peak_mb", 1280),
    ("hosted-database 512 MiB", "database", "streams_mb", 512),
    ("hosted-database 512 MiB", "database", "peak_mb", 512),
):
    ys = [row[key_side][field] for row in lines]
    if any(v is None for v in ys):
        continue
    found = cross(xs, ys, limit)
    if found and found[0] == "line" and found[2] is not None and found[2] > 0:
        candidates.append((found[2], label, field, found[1]))

# The hosted server's remaining ~2 GiB is room to grow past the smallest N, not a
# container cap. Growth is the serving process plus the database, at the
# peak and with the streams held.
if lines and all(row["server"]["peak_mb"] is not None and row["database"]["peak_mb"] is not None for row in lines):
    base_peak = lines[0]["server"]["peak_mb"] + lines[0]["database"]["peak_mb"]
    base_streams = lines[0]["server"]["streams_mb"] + lines[0]["database"]["streams_mb"]
    for label, ys in (
        ("box ~2 GiB free", [row["server"]["peak_mb"] + row["database"]["peak_mb"] for row in lines]),
        ("box ~2 GiB free", [row["server"]["streams_mb"] + row["database"]["streams_mb"] for row in lines]),
    ):
        found = cross(xs, ys, (base_peak if "peak" in label or ys[0] == lines[0]["server"]["peak_mb"] + lines[0]["database"]["peak_mb"] else base_streams) + 2048)
        if found and found[0] == "line" and found[2] and found[2] > 0:
            candidates.append((found[2], "box ~2 GiB free", "growth", found[1]))

flats = []
for key_side, field in (("server", "peak_mb"), ("database", "peak_mb"), ("server", "streams_mb")):
    ys = [row[key_side][field] for row in lines]
    if any(v is None for v in ys):
        continue
    found = slope(xs, ys)
    if found:
        flats.append(found[1])

if len(lines) < 2:
    reading = "one N, no slope"
    alarm = "not named from one N"
elif candidates:
    n_hit, which, _field, per = min(candidates, key=lambda item: item[0])
    reading = "%s at about N=%.0f (%.2f MiB per workspace)" % (which, n_hit, per)
    if which.startswith("hosted-database"):
        alarm = "xlarge-hosted-database over 359 MiB (70% of 512) for 5 minutes; the 90% server alarm stays the last stop"
    elif which.startswith("box"):
        alarm = "the host under 1 GiB free for 5 minutes; hosted-server over 896 MiB stays the other trip; the 90% server alarm stays the last stop"
    else:
        alarm = "hosted-server over 896 MiB (70% of 1280) for 5 minutes; the host under 1 GiB free stays the other trip; the 90% server alarm stays the last stop"
elif flats and max(abs(b) for b in flats) <= 0.05:
    reading = "flat (%.2f MiB per workspace at the steepest of peak and streams). The floor is the one already measured: three idle servers plus meaning take most of the 4.2 GiB the host used, and the ~2 GiB free is the room for hosted to grow" % max(flats, key=abs)
    alarm = "hosted-server over 896 MiB for 5 minutes, or the host under 1 GiB free for 5 minutes, whichever a later slope says comes first. The database's 359 MiB alarm is not the one, because this slope does not reach 512 first. The 90% server alarm stays the last stop"
else:
    reading = "no crossing inside a rising slope"
    alarm = "not named"

def cell(row):
    hits = []
    if row["database"]["peak_mb"] is not None and row["database"]["peak_mb"] >= 512:
        hits.append("hosted-database 512 MiB")
    if row["server"]["peak_mb"] is not None and row["server"]["peak_mb"] >= 1280:
        hits.append("hosted-server 1280 MiB")
    if row["server"]["streams_mb"] is not None and row["server"]["streams_mb"] >= 1280:
        hits.append("hosted-server 1280 MiB at idle")
    return hits[0] if hits else "none at this N"

document = {
    "date": date,
    "machine": machine,
    "spec": 151 if "151-many-tenants" in out else 154,
    "workspace_idle_secs": int(idle_secs),
    "host": {"os": os_name, "arch": arch, "cpus": int(cpus)},
    "storage": storage,
    "profile": profile,
    "surreal": surreal,
    "allocator": allocator,
    "meaning": "off",
    "seconds_of_load": int(seconds),
    "note": (
        "Mac process RSS. The turn is held by a local model at a stub on this machine: a release build refuses the scripted stand-in, and the company model only calls a public https address. Each person sends their own address in X-Forwarded-For, and the server trusts 127.0.0.1 for that header: a release build refuses the testing guard, and one address is 300 ordinary requests a minute. The follow handshake waits 120 seconds. RSS is ps when it is allowed, and libproc's resident size when this sandbox refuses ps; both are the same KiB. The sample card follows its conversation; the partners list and the worklist are opened, and an SSE is kept only where the screen asks for one. server.streams_mb is RSS with those streams and the turn held, before the burst. server.idle_mb is after the seed, before the streams. server.time_peak_mb is /usr/bin/time -l over the whole serve process."
        if lines else
        "Container-only record from the throwaway compose runs; the note inside each run names its limits and container state. The Mac process runs are in the same dated Mac file."
    ),
    "runs": lines,
    "compose": compose,
    "reading": {"first_limit": reading, "alarm": alarm},
}
tmp = out + ".tmp"
with open(tmp, "w") as handle:
    json.dump(document, handle, indent=2)
    handle.write("\n")
os_replace = __import__("os").replace
os_replace(tmp, out)

print()
print("| N | server RSS idle | server peak | database RSS | first limit this row would hit on hosted |")
print("|---|---|---|---|---|")
for row in lines:
    print("| %s | %s | %s | %s | %s |" % (
        row["n"],
        row["server"]["streams_mb"],
        row["server"]["peak_mb"],
        row["database"]["peak_mb"],
        cell(row),
    ))
if compose:
    print()
    for item in compose if isinstance(compose, list) else [compose]:
        state = item.get("server_state") or {}
        print("compose N=%s (cgroup, limits %s / %s / %s): server streams %s peak %s, database peak %s, backup idle %s, follows %s/%s, server %s%s" % (
            item.get("n"),
            item["mem_limit"]["server"], item["mem_limit"]["database"], item["mem_limit"]["backup"],
            item["server_streams_mb"], item["server_peak_mb"],
            item["database_peak_mb"], item["backup_idle_mb"],
            item.get("follows_open"), item.get("n"),
            state.get("status") or "unknown",
            ", OOMKilled" if state.get("oom_killed") else "",
        ))
print()
print("first limit: %s" % reading)
print("alarm: %s" % alarm)
print("wrote %s" % out)

collapse = None
sides = (
    ("server", "idle_mb"), ("server", "streams_mb"), ("server", "peak_mb"), ("server", "after_mb"),
    ("server", "after_idle_mb"),
    ("database", "idle_mb"), ("database", "streams_mb"), ("database", "peak_mb"), ("database", "after_mb"),
    ("database", "after_idle_mb"),
)
for left, right in zip(lines, lines[1:]):
    for side, field in sides:
        a, b = left[side].get(field), right[side].get(field)
        if a is not None and b is not None and a >= 1 and b >= a * 10:
            collapse = "%s %s jumped from %s at N=%s to %s at N=%s" % (
                side, field, a, left["n"], b, right["n"])
for row in lines:
    if row.get("killed"):
        collapse = "a process was killed at N=%s" % row["n"]
if collapse:
    print("COLLAPSE: " + collapse)
    sys.exit(2)
PY
}

mkdir -p "$WORK"
: >"$WORK/runs.jsonl"
if [ "${ONLY_COMPOSE:-0}" != 1 ]; then
  build
  start_stub 127.0.0.1
  for N in "${SIZES[@]}"; do
    run_mac "$N"
    # On disk before the next size, and before the container run: a failure
    # there must not take the native numbers with the temporary directory.
    set +e
    write_report
    set +e
    if [ "$PROTOCOL_FAILED" = 1 ]; then
      printf 'the load did not open everything the spec names; the numbers stay in %s\n' "$OUT" >&2
    fi
  done
else
  # With an existing OUT this keeps its process runs and adds the container
  # ones; without one it writes a container-only record.
  if [ -f "$OUT" ]; then
    python3 - "$OUT" "$WORK/runs.jsonl" <<'PY'
import json, sys
document = json.load(open(sys.argv[1]))
with open(sys.argv[2], "w") as handle:
    for run in document["runs"]:
        handle.write(json.dumps(run) + "\n")
PY
  fi
fi

if [ "$COMPOSE" = 1 ]; then
  run_compose
fi

set +e
write_report
report=$?
set +e
if [ "$PROTOCOL_FAILED" = 1 ]; then
  printf 'the load did not open everything the spec names; the numbers are in %s\n' "$OUT" >&2
fi
[ "$report" = 0 ] || fail "RSS collapsed between two neighbouring N, or a process was killed"
[ "$report" != 2 ] || fail "RSS collapsed"
say "passed"
