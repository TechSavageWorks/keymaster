#!/usr/bin/env bash
# Tracked-root allowlist (docs/REPOSITORY_STANDARDS.md section 3).
# Usage: scripts/check-root.sh [dir]           check dir (default: repo root)
#        scripts/check-root.sh --self-test      prove the check fails on an extra root file
# CNAME and index.html are the download page GitHub Pages serves from the root.
# Works from a source archive without .git: it lists the directory itself.
set -euo pipefail

ALLOWED=(
  README.md AGENTS.md CLAUDE.md DEVELOPMENT_HANDOFF.md ROADMAP.md LICENSE
  .gitignore .gitattributes .github
  Cargo.toml Cargo.lock .cargo
  CNAME index.html
  crates docs scripts
)

check() {
  local dir=$1 bad=0 name ok a
  for path in "$dir"/* "$dir"/.[!.]*; do
    [ -e "$path" ] || continue
    name=$(basename "$path")
    [ "$name" = ".git" ] || [ "$name" = "target" ] && continue
    ok=0
    for a in "${ALLOWED[@]}"; do [ "$name" = "$a" ] && ok=1 && break; done
    if [ $ok = 0 ]; then echo "Not allowed in the repository root: $name"; bad=1; fi
  done
  return $bad
}

if [ "${1:-}" = "--self-test" ]; then
  root=$(cd "$(dirname "$0")/.." && pwd)
  tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
  for a in "${ALLOWED[@]}"; do [ -e "$root/$a" ] && cp -r "$root/$a" "$tmp/"; done
  check "$tmp" >/dev/null || { echo "FAIL: a clean copy of the allowed files was rejected"; exit 1; }
  touch "$tmp/stray-notes.txt"
  if check "$tmp" >/dev/null; then echo "FAIL: the check accepted stray-notes.txt in the root"; exit 1; fi
  echo "Root check self-test passed (clean copy accepted, stray file rejected)."
  exit 0
fi

dir=${1:-$(cd "$(dirname "$0")/.." && pwd)}
check "$dir" && echo "Root check passed."
