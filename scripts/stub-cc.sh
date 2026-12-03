#!/bin/sh
# Stub C compiler for `cargo check --target *-apple-darwin` on Linux.
# cc-rs detects the family with `-E`: answer as clang does. Otherwise
# write an empty object for -o and ignore everything else (check never links).
for a in "$@"; do
  [ "$a" = "-?" ] && exit 1
  if [ "$a" = "-E" ]; then echo '#pragma message "clang"' ; echo '#pragma message "gcc"' >&2; echo 'clang' >&2; exit 0; fi
done
out=""
while [ $# -gt 0 ]; do
  case "$1" in -o) out="$2"; shift;; -o*) out="${1#-o}";; esac
  shift
done
[ -n "$out" ] && : > "$out"
exit 0
