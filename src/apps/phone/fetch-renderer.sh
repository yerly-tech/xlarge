#!/usr/bin/env bash
# The A2UI renderer this app draws with, a2ui-nsh, at the commit named in
# a2ui-nsh.rev, unpacked into target/a2ui-nsh, where the nsh.json files look for
# it. Give another repository (a local clone) as the first argument.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd -P)"
root="$(cd "$here/../../.." && pwd -P)"
source="${1:-https://github.com/yerlytech/a2ui-nsh.git}"
rev="$(tr -d '[:space:]' < "$here/a2ui-nsh.rev")"
out="$root/target/a2ui-nsh"
if [ -f "$out/.rev" ] && [ "$(cat "$out/.rev")" = "$rev" ]; then
  exit 0
fi
git="$root/target/a2ui-nsh.git"
[ -d "$git" ] || git init --quiet --bare "$git"
git -C "$git" fetch --quiet --depth 1 "$source" "$rev"
mkdir -p "$out"
git -C "$git" archive "$rev" nsh.json tsconfig.json LICENSE src | tar -x -C "$out"
printf '%s\n' "$rev" > "$out/.rev"
echo "a2ui-nsh $rev is in target/a2ui-nsh"
