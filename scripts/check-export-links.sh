#!/usr/bin/env bash
# The link check of the public export: run by scripts/fresh-history.sh on the
# exported tree, and runnable on its own.
#
#   scripts/check-export-links.sh <repo-dir>
#
# Over the tracked files of <repo-dir> it fails when
#   - a path under docs/specs, the roadmap or the going-public page is tracked:
#     the specs are the company's private design notes, the roadmap its plan
#     and work log, and the going-public page the maintainer's own steps for
#     publishing. None of them documents the product or holds a step for a
#     reader or a contributor, so none leaves the private repository;
#   - a file points a reader into docs/specs, at the roadmap or at the
#     going-public page (a path or a link there), which the export would leave
#     pointing at nothing;
#   - a comparison page (docs/*-comparison.md) is tracked: it weighs the
#     product against other ERPs, and the company names no competitor in
#     public;
#   - a file names the ERP whose export the import module reads (the word,
#     in any case), outside that import code itself (IMPORT_CODE below);
#   - a relative link of a Markdown file (inline [text](target) or a reference
#     line [name]: target) names a file or folder that is not in the tree.
# Links in fenced code blocks and in inline code are not links. Web addresses,
# mail addresses and links to an anchor of the same page are not checked.
# Every finding is printed as <file>:<line>: <what>; the exit is 1 when there
# is one, 0 when there is none.
set -euo pipefail

if [ "$#" -ne 1 ] || [ ! -d "$1" ]; then
  echo "usage: scripts/check-export-links.sh <repo-dir>" >&2
  exit 2
fi
dir="$(cd "$1" && pwd -P)"
git -C "$dir" rev-parse --git-dir >/dev/null 2>&1 \
  || { echo "link check: $dir is not a git repository." >&2; exit 2; }

found=0
report() {
  echo "$1"
  found=$((found + 1))
}

# 1. No spec, no roadmap and no going-public page in the tree. A dot is
# written [.] (a git pathspec and an extended regular expression both read it
# as a dot) so that no line of this file is a pointer itself.
while IFS= read -r path; do
  report "$path: a private spec is in the tree"
done < <(git -C "$dir" ls-files -- docs/specs)
while IFS= read -r path; do
  report "$path: the private roadmap is in the tree"
done < <(git -C "$dir" ls-files -- 'docs/roadmap[.]md')
while IFS= read -r path; do
  report "$path: the private going-public page is in the tree"
done < <(git -C "$dir" ls-files -- 'docs/going-public[.]md')
while IFS= read -r path; do
  report "$path: a comparison with other ERPs is in the tree"
done < <(git -C "$dir" ls-files -- 'docs/*-comparison[.]md')

# 2. No pointer to one: a path in the folder, or a relative link into it from
# docs/ (to specs/NNN or ../specs/NNN). The slash is written [/] so that this
# line is not a pointer itself.
while IFS= read -r hit; do
  report "$hit  <- points into the private specs"
done < <(git -C "$dir" grep -n -I -E 'docs/specs[/]|\]\((\.\./)*specs[/]|\]: *(\.\./)*specs[/]' -- . ':(exclude)docs/specs' || true)
while IFS= read -r hit; do
  report "$hit  <- points at the private roadmap"
done < <(git -C "$dir" grep -n -I -E '(^|[^a-zA-Z0-9_-])roadmap[.]md' -- . || true)
# The class before the name lets the ADR whose file name ends in the same words
# through: it is exported, and linked.
while IFS= read -r hit; do
  report "$hit  <- points at the private going-public page"
done < <(git -C "$dir" grep -n -I -E '(^|[^a-zA-Z0-9_-])going-public[.]md' -- . || true)

# 3. No competitor named. The one exception is the code that imports another
# system's export: it has to say whose export it reads. That is the module (the
# renamed module's earlier key, one constant in its lib.rs), its fixtures and tests, its wiring into the server, harbor and the catalog, the
# pages generated from the catalog, the lock files, the schema fixtures, the
# rule list's row for it and the changelog's lines about it. The word is
# written with its second letter in brackets, here and in each pathspec, so
# that no line of this file is a hit itself. A word is a whole word: a table
# name such as the import's own preview table is an identifier, not a hit.
IMPORT_CODE=(
  'src/modules/[o]doo/*'
  src/modules/erp_import/src/lib.rs
  'src/apps/server/tests/fixtures/[o]doo/*'
  'src/apps/web/tests/[o]doo.spec.ts'
  src/harbor/src/office.rs
  src/apps/harbor/src/cli.rs
  src/apps/harbor/src/cli/args.rs
  src/apps/harbor/src/cli/tests.rs
  src/apps/harbor/src/mcp.rs
  src/catalog/apps.toml
  'src/catalog/i18n/*.toml'
  docs/apps.md
  docs/api/openapi.json
  docs/invariants.md
  src/apps/server/Cargo.toml
  src/apps/server/src/modules.rs
  src/apps/server/src/module_walks.rs
  src/apps/server/src/screen_walks/every_field.rs
  src/apps/server/tests/fixtures/kind-grants.toml
  'src/apps/server/tests/fixtures/bce99de/*'
  'src/apps/server/tests/fixtures/surrealdb-3.3.5/*'
  src/platform/tests/fixtures/schema-versions.toml
  '*Cargo.lock'
  CHANGELOG.md
)
while IFS= read -r hit; do
  report "$hit  <- names another ERP"
done < <(git -C "$dir" grep -n -I -i -w -E 'o[d]oo' -- . "${IMPORT_CODE[@]/#/:(exclude)}" || true)

# 4. Every relative Markdown link resolves.
links() {
  # file<TAB>line<TAB>target, outside fenced code and inline code.
  awk '
    BEGIN { OFS = "\t" }
    /^[ \t]*(```|~~~)/ { fence = !fence; next }
    fence { next }
    {
      line = $0
      gsub(/`[^`]*`/, "", line)
      rest = line
      while (match(rest, /\]\([^)]*\)/)) {
        target = substr(rest, RSTART + 2, RLENGTH - 3)
        rest = substr(rest, RSTART + RLENGTH)
        print FILENAME, FNR, target
      }
      # A reference line; a footnote ([^name]: text) is not one.
      if (match(line, /^[ \t]*\[[^]^][^]]*\]:[ \t]*[^ \t]+/)) {
        target = substr(line, RSTART, RLENGTH)
        sub(/^[ \t]*\[[^]^][^]]*\]:[ \t]*/, "", target)
        print FILENAME, FNR, target
      }
    }
  ' "$@"
}
cd "$dir"
while IFS=$'\t' read -r file line target; do
  # <target> and a title after the target: the target alone.
  target="${target#<}"
  target="${target%%>*}"
  target="${target%% *}"
  case "$target" in
    "" | "#"*) continue ;;
    [a-zA-Z]*:*) continue ;; # https:, mailto: and every other scheme
  esac
  path="${target%%#*}"
  path="${path%%\?*}"
  [ -n "$path" ] || continue
  case "$path" in
    /*) resolved=".$path" ;;
    *) resolved="$(dirname "$file")/$path" ;;
  esac
  if [ ! -e "$resolved" ]; then
    report "$file:$line: a link to $target, which is not in the tree"
  fi
done < <(git ls-files -- '*.md' | while IFS= read -r f; do links "$f"; done)

if [ "$found" -gt 0 ]; then
  echo "link check: $found finding(s) in $dir." >&2
  exit 1
fi
echo "link check: no private spec, roadmap or going-public page, no pointer to one, no competitor named and no broken link in $dir."
