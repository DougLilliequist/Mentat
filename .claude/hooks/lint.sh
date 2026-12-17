#!/bin/sh
# After an edit: checks Mentat's own rules when its source changed since the last time that was fine.
# It looks at this folder only, wherever the session was started, and never at a project that Mentat shows.
cat >/dev/null
cd "$(dirname "$0")/../.." || exit 0
ok=target/.lint-ok
[ -e "$ok" ] && [ -z "$(find src lint sgconfig.yml -type f -newer "$ok" -print -quit)" ] && exit 0
command -v ast-grep >/dev/null || exit 0
mkdir -p target
: > "$ok.new"
if out=$(ast-grep scan --report-style medium 2>/dev/null); then
  mv "$ok.new" "$ok"
else
  rm -f "$ok.new"
  printf 'Mentat rule broken (rules: %s/lint/rules, reasons: AGENTS.md):\n%s\n' "$PWD" "$out" >&2
  exit 2
fi
