#!/usr/bin/env bash
# A stale libtest filter exits zero. Require a passing test as well as
# cargo's exit status, even when the package has several test binaries.
set -euo pipefail
cargo test "$@" | awk '
  { print }
  /^test result: ok[.] [1-9][0-9]* passed/ { passed = 1 }
  END {
    if (!passed) {
      print "cargo test reported no passing tests" > "/dev/stderr"
      exit 1
    }
  }
'
