#!/usr/bin/env bash
# The SurrealDB server this project is pinned to (the `surrealdb` row of
# docs/upstream.toml), or the version named as the first argument: fetched once
# into a folder named by its version, checked against the SHA-256 published
# beside it, and its path printed (spec 137).
#
# Not the `surreal` on the PATH, which is whatever a package manager or another
# project put there: Homebrew lagged 3.3.0 by weeks, and yerly runs 3.3.0 from
# ~/.local/bin while this project is on 4.1.4. A rehearsal against it proves
# something about a server this product does not run. 3.3.1 to 3.3.4 have no
# GitHub release; download.surrealdb.com, where SurrealDB's own installer
# fetches from, has every one (measured 2026-10-14).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
version="${1:-}"
if [ -z "$version" ]; then
  version="$(awk '
    /^\[\[watch\]\]/ { row = 0 }
    /^name = "surrealdb"$/ { row = 1 }
    row && /^pin = / { gsub(/"/, "", $3); print $3; exit }
  ' "$root/docs/upstream.toml")"
fi
[ -n "$version" ] || { echo "docs/upstream.toml pins no surrealdb" >&2; exit 1; }

case "$(uname -s)" in
  Darwin) os=darwin ;;
  Linux) os=linux ;;
  *) echo "no SurrealDB build is fetched for $(uname -s) here: set SURREAL=/path/to/surreal" >&2; exit 1 ;;
esac
case "$(uname -m)" in
  arm64 | aarch64) arch=arm64 ;;
  x86_64 | amd64) arch=amd64 ;;
  *) echo "no SurrealDB build is fetched for $(uname -m) here: set SURREAL=/path/to/surreal" >&2; exit 1 ;;
esac

dir="${XDG_DATA_HOME:-$HOME/.local/share}/surrealdb/$version"
program="$dir/surreal"
if [ -x "$program" ]; then
  echo "$program"
  exit 0
fi

name="surreal-v$version.$os-$arch"
url="https://download.surrealdb.com/v$version"
# A folder of its own for what is downloaded, away from this script.
tmp="$(mktemp -d "${TMPDIR:-/tmp}/surreal-get.XXXXXXXX")"
trap 'rm -rf "$tmp"' EXIT
echo "fetching SurrealDB $version for $os-$arch from $url" >&2
curl -fsSL --max-time 600 -A surreal-get -o "$tmp/$name.tgz" "$url/$name.tgz"
curl -fsSL --max-time 60 -A surreal-get -o "$tmp/$name.txt" "$url/$name.txt"

want="$(awk '{ print $1; exit }' "$tmp/$name.txt")"
if command -v sha256sum >/dev/null; then
  got="$(sha256sum "$tmp/$name.tgz" | awk '{ print $1 }')"
else
  got="$(shasum -a 256 "$tmp/$name.tgz" | awk '{ print $1 }')"
fi
if [ "$got" != "$want" ]; then
  echo "the download is not the one SurrealDB published: SHA-256 $got, published $want" >&2
  exit 1
fi

mkdir "$tmp/unpacked"
tar -xzf "$tmp/$name.tgz" -C "$tmp/unpacked"
[ -f "$tmp/unpacked/surreal" ] || { echo "$name.tgz holds no surreal program" >&2; exit 1; }
said="$("$tmp/unpacked/surreal" version | head -1)"
case "$said" in
  "$version "*) ;;
  *) echo "the program says it is '$said', not $version" >&2; exit 1 ;;
esac
mkdir -p "$dir"
mv "$tmp/unpacked/surreal" "$program"
echo "$program"
