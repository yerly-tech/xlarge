#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

# The glob gives us release order. Git leaves no folder after the last fold.
shopt -s nullglob dotglob
set -- changes/*
if (( $# == 0 )); then
  echo "No changelog entries to fold."
  exit 0
fi

name='^changes/(added|changed|removed|fixed|security)-[a-z0-9]+(-[a-z0-9]+)*\.md$'
for file in "$@"; do
  if [[ ! -f $file || -L $file || ! $file =~ $name ]]; then
    echo "Invalid changelog file: $file" >&2
    exit 1
  fi
  if [[ $(head -c 2 "$file") != '- ' ]]; then
    echo "$file must start with '- '" >&2
    exit 1
  fi
done

tmp=$(mktemp CHANGELOG.md.XXXXXX)
trap 'rm -f "$tmp"' EXIT
cp -p CHANGELOG.md "$tmp"
# Append after the last nonblank line, before any separator or release links.
# Keep the original final newline (or its absence) even after awk reads it.
awk -v last="$(tail -c 1 CHANGELOG.md)" '
  FILENAME != "CHANGELOG.md" {
    split(FILENAME, parts, /[\/-]/)
    entries[parts[2]] = entries[parts[2]] "\n" $0
    next
  }
  {
    lines[FNR] = $0
    if (/^## /) {
      active = ($0 == "## [Unreleased]" || / - unreleased$/)
      section = ""
    }
    if (active && /^### /) section = tolower($2)
    if (/^\[[^]]+\]:/) section = ""
    if (section && NF) endline[section] = FNR
  }
  END {
    for (s in entries) {
      if (!(s in endline)) {
        print "Missing unreleased section: " s > "/dev/stderr"
        exit 1
      }
      i = endline[s]
      lines[i] = lines[i] entries[s]
    }
    for (i = 1; i <= FNR; i++)
      printf "%s%s", lines[i], (i == FNR && last != "" ? "" : "\n")
  }
' "$@" CHANGELOG.md > "$tmp"

mv "$tmp" CHANGELOG.md
rm "$@"
printf 'Folded %s\n' "$@"
