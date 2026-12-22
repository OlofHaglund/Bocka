#!/usr/bin/env bash
# build.sh SRC OUT: builds SRC/docs into OUT for /doc with the locked gems. Needs Ruby
# and bundler, and VERSION (the app version shown in the footer) in the environment.
# Used by scripts/docs.sh and the Containerfile.
set -euo pipefail
SRC="$1"; OUT="$2"
: "${VERSION:?VERSION must be set}"
[[ "$VERSION" =~ ^[0-9A-Za-z.+-]+$ ]] || { echo "bad VERSION" >&2; exit 1; }
export BUNDLE_GEMFILE="$SRC/doc-build/Gemfile" BUNDLE_FROZEN=true
bundle install --quiet
WORK="$(mktemp -d)"
cp -r "$SRC/docs" "$WORK/src"
# Just the Docs puts this file in the footer of every page.
mkdir -p "$WORK/src/_includes"
printf '<p>Documentation for Bocka version %s</p>\n' "$VERSION" >"$WORK/src/_includes/footer_custom.html"
JEKYLL_ENV=production bundle exec jekyll build --quiet --source "$WORK/src" --destination "$WORK/site" \
  --config "$WORK/src/_config.yml,$SRC/doc-build/_config.yml"
rm -rf "${OUT:?}"/* && cp -r "$WORK/site/." "$OUT/"
