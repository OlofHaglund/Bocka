#!/usr/bin/env bash
# Prints the container image tags for a git ref, one per line (PB001,
# design/release.md "Triggers and tags"). The release workflow's only place for
# tag logic.
#
# Usage:
#   scripts/image-tags.sh <git ref> <commit sha>
#
#   refs/heads/main          -> main, main-<first 7 chars of the sha>
#   refs/tags/vX.Y.Z         -> vX.Y.Z, latest
#   refs/tags/vX.Y.Z-<pre>   -> vX.Y.Z-<pre> only (a pre-release never moves latest)
#
# Anything else (another branch, `v1.2`, `1.2.3`, `latest`, a tag longer than
# 64 characters, a sha that is not 40 lowercase hex characters, extra
# arguments) exits non-zero with nothing on stdout; the reason goes to stderr.
# Tags are only printed after every check has passed, so a caller never sees a
# partial list.
set -euo pipefail

# Version tag pattern from design/release.md: vMAJOR.MINOR.PATCH without
# leading zeros, with an optional pre-release part.
readonly VERSION_RE='^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?$'
readonly MAX_TAG_LEN=64

# fail MESSAGE: prints MESSAGE to stderr and exits with status 1.
fail() {
  printf 'image-tags.sh: %s\n' "$1" >&2
  exit 1
}

if [ "$#" -ne 2 ]; then
  printf 'usage: %s <git ref> <commit sha>\n' "${0##*/}" >&2
  exit 2
fi

ref="$1"
sha="$2"

[[ "$sha" =~ ^[0-9a-f]{40}$ ]] || fail "commit sha must be 40 lowercase hex characters"

case "$ref" in
  refs/heads/main)
    printf '%s\n' "main" "main-${sha:0:7}"
    ;;
  refs/tags/*)
    tag="${ref#refs/tags/}"
    [ "${#tag}" -le "$MAX_TAG_LEN" ] || fail "tag is longer than $MAX_TAG_LEN characters"
    [[ "$tag" =~ $VERSION_RE ]] || fail "tag is not vMAJOR.MINOR.PATCH[-pre-release]"
    if [ -n "${BASH_REMATCH[4]}" ]; then
      printf '%s\n' "$tag"
    else
      printf '%s\n' "$tag" "latest"
    fi
    ;;
  *)
    fail "ref is neither refs/heads/main nor a refs/tags/v* release tag"
    ;;
esac
