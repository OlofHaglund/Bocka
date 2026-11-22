#!/usr/bin/env bash
# Table-driven test of scripts/image-tags.sh (PB001 "Validation checks (tests)",
# "Tag logic"; design/release.md "Triggers and tags").
#
# Usage:
#   scripts/test-image-tags.sh
#
# Every case prints PASS or FAIL with its PB001 abuse-case ID: A5 (tag
# confusion: which tags a ref publishes, `latest` only for a final release) and
# A8 (hostile ref names are refused). A rejected input must exit non-zero AND
# print nothing on stdout (a caller never sees a partial tag list). Exit status
# 1 if any case FAILed. Needs only bash. scripts/check-workflow.sh runs this
# script too.
# Hostile inputs such as '$(id)' are single-quoted on purpose: they must reach
# image-tags.sh unexpanded.
# shellcheck disable=SC2016
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TAGS="$ROOT/scripts/image-tags.sh"
FAILS=0
CASES=0

SHA="0123456789abcdef0123456789abcdef01234567"
NL=$'\n'

pass() { printf 'PASS  %-9s %s\n' "$1" "$2"; }
fail() { printf 'FAIL  %-9s %s\n' "$1" "$2"; FAILS=$((FAILS + 1)); }

# run ARGS...: runs image-tags.sh; sets OUT (stdout), ERR (stderr) and RC.
run() {
  local errf
  errf="$(mktemp)"
  OUT="$(bash "$TAGS" "$@" 2>"$errf")"
  RC=$?
  ERR="$(cat "$errf")"
  rm -f "$errf"
}

# accept ID DESC EXPECTED REF SHA: the run succeeds and prints exactly EXPECTED
# (lines joined with newlines).
accept() {
  local id="$1" desc="$2" expected="$3"; shift 3
  CASES=$((CASES + 1))
  run "$@"
  if [ "$RC" -eq 0 ] && [ "$OUT" = "$expected" ]; then
    pass "$id" "$desc -> $(tr '\n' ' ' <<<"$OUT")"
  else
    fail "$id" "$desc: rc=$RC stdout=$(printf '%q' "$OUT"), expected rc=0 stdout=$(printf '%q' "$expected")"
  fi
}

# reject ID DESC WANT_RC ARGS...: the run exits non-zero (exactly WANT_RC when
# it is not "any") with empty stdout and a reason on stderr.
reject() {
  local id="$1" desc="$2" want="$3"; shift 3
  CASES=$((CASES + 1))
  run "$@"
  if [ "$RC" -eq 0 ]; then
    fail "$id" "$desc: accepted (rc=0, stdout=$(printf '%q' "$OUT"))"
  elif [ "$want" != any ] && [ "$RC" -ne "$want" ]; then
    fail "$id" "$desc: rc=$RC, expected $want"
  elif [ -n "$OUT" ]; then
    fail "$id" "$desc: rc=$RC but stdout not empty: $(printf '%q' "$OUT")"
  elif [ -z "$ERR" ]; then
    fail "$id" "$desc: rc=$RC but no reason on stderr"
  else
    pass "$id" "$desc rejected (rc=$RC, no stdout)"
  fi
}

# ---- accepted refs ------------------------------------------------------------
accept PB001-A5 "main -> main, main-<7 hex>" "main${NL}main-0123456" refs/heads/main "$SHA"
accept PB001-A5 "v1.2.3 -> v1.2.3, latest" "v1.2.3${NL}latest" refs/tags/v1.2.3 "$SHA"
accept PB001-A5 "v1.2.3-rc.1 -> only v1.2.3-rc.1 (no latest)" "v1.2.3-rc.1" refs/tags/v1.2.3-rc.1 "$SHA"
accept PB001-A5 "v0.0.0 -> v0.0.0, latest" "v0.0.0${NL}latest" refs/tags/v0.0.0 "$SHA"
accept PB001-A5 "v10.20.30 -> v10.20.30, latest" "v10.20.30${NL}latest" refs/tags/v10.20.30 "$SHA"
accept PB001-A5 "v1.0.0-beta -> only itself" "v1.0.0-beta" refs/tags/v1.0.0-beta "$SHA"
accept PB001-A5 "v1.0.0-alpha.1-x -> only itself" "v1.0.0-alpha.1-x" refs/tags/v1.0.0-alpha.1-x "$SHA"
accept PB001-A5 "v1.2.3-0 (numeric pre-release) -> only itself" "v1.2.3-0" refs/tags/v1.2.3-0 "$SHA"
# A tag of exactly 64 characters is still accepted (the limit is inclusive).
TAG64="v1.2.3-$(printf 'a%.0s' $(seq 1 57))"
accept PB001-A5 "64-character pre-release tag -> only itself" "$TAG64" "refs/tags/$TAG64" "$SHA"

# ---- rejected refs (exit non-zero, nothing on stdout) ------------------------------
reject PB001-A5 "v1.2 (two parts)" any refs/tags/v1.2 "$SHA"
reject PB001-A5 "1.2.3 (no v)" any refs/tags/1.2.3 "$SHA"
reject PB001-A5 "tag latest" any refs/tags/latest "$SHA"
reject PB001-A5 "tag main" any refs/tags/main "$SHA"
reject PB001-A5 "v01.2.3 (leading zero)" any refs/tags/v01.2.3 "$SHA"
reject PB001-A5 "v1.02.3 (leading zero)" any refs/tags/v1.02.3 "$SHA"
reject PB001-A5 "v1.2.03 (leading zero)" any refs/tags/v1.2.03 "$SHA"
reject PB001-A5 "V1.2.3 (uppercase V)" any refs/tags/V1.2.3 "$SHA"
reject PB001-A5 "v1.2.3.4 (four parts)" any refs/tags/v1.2.3.4 "$SHA"
reject PB001-A5 "v1.2.3- (empty pre-release)" any refs/tags/v1.2.3- "$SHA"
reject PB001-A5 "v1.2.3+build (build metadata)" any refs/tags/v1.2.3+build "$SHA"
reject PB001-A5 "v1.2.3_rc (underscore)" any refs/tags/v1.2.3_rc "$SHA"
reject PB001-A5 "65-character valid-looking tag" any "refs/tags/${TAG64}a" "$SHA"
reject PB001-A5 "empty tag (refs/tags/)" any refs/tags/ "$SHA"
reject PB001-A8 'v1.2.3$(id) (command substitution)' any 'refs/tags/v1.2.3$(id)' "$SHA"
reject PB001-A8 'v1.2.3`id` (backticks)' any 'refs/tags/v1.2.3`id`' "$SHA"
reject PB001-A8 "v1.2.3;id (semicolon)" any 'refs/tags/v1.2.3;id' "$SHA"
reject PB001-A8 "v1.2.3 with a trailing space" any 'refs/tags/v1.2.3 ' "$SHA"
reject PB001-A8 "v1.2.3 with a leading space" any 'refs/tags/ v1.2.3' "$SHA"
reject PB001-A8 "tag with a newline (v1.2.3\\nlatest)" any "refs/tags/v1.2.3${NL}latest" "$SHA"
reject PB001-A8 "tag with a trailing newline" any "refs/tags/v1.2.3${NL}" "$SHA"
reject PB001-A8 "tag with a tab" any $'refs/tags/v1.2.3\t' "$SHA"
reject PB001-A8 "tag with a slash (v1.2.3/x)" any refs/tags/v1.2.3/x "$SHA"
reject PB001-A5 "bare tag name without refs/tags/" any v1.2.3 "$SHA"
reject PB001-A2 "branch other than main (refs/heads/dev)" any refs/heads/dev "$SHA"
reject PB001-A2 "refs/heads/mainx" any refs/heads/mainx "$SHA"
reject PB001-A2 "refs/heads/feature/main" any refs/heads/feature/main "$SHA"
reject PB001-A2 "refs/heads/v1.2.3 (version-named branch)" any refs/heads/v1.2.3 "$SHA"
reject PB001-A2 "refs/heads/main/x" any refs/heads/main/x "$SHA"
reject PB001-A2 "pull request ref" any refs/pull/1/merge "$SHA"
reject PB001-A2 "bare main without refs/heads/" any main "$SHA"
reject PB001-A2 "empty ref" any "" "$SHA"
reject PB001-A8 "main with an uppercase sha" any refs/heads/main "${SHA^^}"
reject PB001-A8 "main with a short sha (7 hex)" any refs/heads/main 0123456
reject PB001-A8 "main with a 41-character sha" any refs/heads/main "${SHA}0"
reject PB001-A8 "main with a non-hex sha" any refs/heads/main "g123456789abcdef0123456789abcdef01234567"
reject PB001-A8 'main with $(id) in the sha' any refs/heads/main '0123456$(id)89abcdef0123456789abcdef0123'
reject PB001-A8 "main with a sha plus newline" any refs/heads/main "${SHA}${NL}"
reject PB001-A8 "main with an empty sha" any refs/heads/main ""
# The script's header says any sha that is not 40 lowercase hex characters
# exits non-zero, for tags as well as for main.
reject PB001-A8 "tag with a non-hex sha (BUG if accepted: the header promises a refusal)" any refs/tags/v1.2.3 'not-a-sha$(id)'
reject PB001-A8 "tag with an empty sha (BUG if accepted: the header promises a refusal)" any refs/tags/v1.2.3 ""

# ---- argument count (exit 2) ---------------------------------------------------
reject PB001-A8 "no arguments" 2
reject PB001-A8 "one argument" 2 refs/heads/main
reject PB001-A8 "three arguments" 2 refs/heads/main "$SHA" extra
reject PB001-A8 "three arguments with a valid tag" 2 refs/tags/v1.2.3 "$SHA" latest

echo
echo "image-tags.sh: $CASES case(s), $FAILS failure(s)."
[ "$FAILS" -eq 0 ]
