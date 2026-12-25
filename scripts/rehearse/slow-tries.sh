#!/usr/bin/env bash
# How many tries a write needs when several people write one row at once and
# every attempt is slow: the measurement `LEAST_TRIES` (the platform's
# `db/guarded.rs`) was chosen from. It prints a line for each size of crowd
# and refuses nothing.
#
# On surrealkv unless told otherwise, as a server keeps its data.
STORAGE="${STORAGE:-surrealkv}"
source "$(dirname "$0")/common.sh"

start_database
say "a crowd on one row, each attempt held 400 ms, ten rounds a size"
(cd "$ROOT" && XLARGE_REHEARSAL_DB="$DB" cargo test -q -p xlarge-platform --lib \
  -- --ignored --nocapture tries_a_slow_contended_write_needs) || fail "the measurement"
