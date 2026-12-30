#!/usr/bin/env bash
# Smoke test for the self-hosted container and its volume (DP001, design/deployment.md).
#
# Usage:
#   scripts/smoke-deploy.sh [--skip-build] [--only run|kube|compose|image] [--image TAG]
#                           [--expect-labels]
#
#   --skip-build   reuse the existing image (default tag localhost/bocka:dev)
#                  instead of running `podman build -f Containerfile`
#   --only X       run only the image checks plus one scenario: run, kube or compose
#                  (`--only image` runs the image checks alone)
#   --image TAG    image tag to build or reuse (default localhost/bocka:dev;
#                  the Kubernetes manifest refers to that tag; for another tag
#                  a temporary copy of the manifest names TAG instead)
#   --expect-labels
#                  require the OCI labels org.opencontainers.image.source,
#                  .revision and .version (set by the release workflow, PB001;
#                  local builds have none, so the check is SKIPped without
#                  this flag). SMOKE_EXPECT_LABELS=1 does the same.
#
# The image is distroless (PB001): no shell or tools inside, so everything is inspected
# from the host: the image filesystem through `podman create` + `podman export | tar -t`,
# the app process through /proc/<pid> of its host PID (UIDs mapped back through its
# uid_map), and the volume through `podman volume export | tar`.
#
# The run scenario takes the command of docs/installation/podman.md, with other names,
# port and image. It also starts the image as it must not be started: without DATA_FILE,
# with the settings of version 0.4, and with a volume it can't write to.
#
# The image checks also look at the user guide in /app/site/doc (DOC001): a page
# for every docs/*.md with the version of Cargo.toml; every scenario opens /doc
# over HTTP with and without a login.
#
# The pages of the tasks are made in the browser, so the HTML has none of them: the script
# creates tasks as a device does (`POST /sync`, design/sync.md) and reads them in the
# backup (`GET /settings/backup.json`). Every scenario checks that the pages stay empty.
#
# The kube scenario also logs in, changes the password, writes a task, sends
# rejected input and logs out, and then searches the logs (before and after the
# restart) for every password, session token, hash and task text it used. A finding names the kind of value, never the value.
#
# Every check prints PASS, FAIL or SKIP with the abuse-case ID (DP001, PB001, or
# AU002/AU007 for the log search). The exit status is 1 if any check FAILed (SKIPs
# do not fail). Compose checks are SKIPped when no compose tool (podman compose,
# docker compose, podman-compose, docker-compose) works.
#
# Isolation: throwaway passwords and an env file live in a `mktemp -d` directory,
# never the project .env. Host ports 28000 (compose), 28001 (kube) and 28002
# (run) are used, not 3000: below 32768, where Linux takes the ports of outgoing connections. Everything the script creates (pod, containers, volumes,
# the stopped container used to list the image filesystem) is removed by the EXIT
# trap. A scenario refuses to start when resources with the names it uses already
# exist, so it never touches something that is not its own.
#
# Needs: podman, curl, bash, sed, grep, tar. shellcheck is optional.
# `test && pass ... || fail ...` is used on purpose: pass and fail always succeed.
# shellcheck disable=SC2015
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

IMAGE="localhost/bocka:dev"
SKIP_BUILD=0
ONLY=""
COMPOSE_PORT=28000
KUBE_PORT=28001
RUN_PORT=28002
KUBE_POD="bocka-pod"
KUBE_APP="bocka-pod-app"
KUBE_VOLUME="bocka-file"
COMPOSE_PROJECT="bocka-smoke"
COMPOSE_VOLUME="${COMPOSE_PROJECT}_data"
RUN_CTR="bocka-smoke-run"
RUN_VOLUME="bocka-smoke-run-data"
BAD_CTR="bocka-smoke-bad"
FS_CTR="bocka-smoke-fs"
# The version of the checkout, which the guide at /doc must show (DOC001-A4).
APP_VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)"
EXPECT_LABELS="${SMOKE_EXPECT_LABELS:-0}"

while [ $# -gt 0 ]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1 ;;
    --only) shift; ONLY="${1:-}" ;;
    --image) shift; IMAGE="${1:-}" ;;
    --expect-labels) EXPECT_LABELS=1 ;;
    -h|--help) sed -n '2,/^set -euo/{/^#/p}' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done
case "$ONLY" in ""|run|kube|compose|image) ;; *) echo "--only takes run, kube, compose or image" >&2; exit 2 ;; esac

WORK="$(mktemp -d)"
# rand: 40 random hex digits (letters and digits only, so no encoding changes them).
rand() { od -An -N20 -tx1 /dev/urandom | tr -d ' \n'; }
PASSWORD="$(rand)" # the owner's password
FAILS=0
COMPOSE=()

# compose ARGS...: the compose tool on the project of this test. The second file names the
# image under test, and the env file hides the project .env.
compose() {
  "${COMPOSE[@]}" -p "$COMPOSE_PROJECT" -f compose.yaml -f "$WORK/image.yaml" --env-file "$WORK/compose.env" "$@"
}
# compose_container SERVICE: prints the container id of SERVICE in the smoke
# project. `compose ps -q SERVICE` is Docker Compose syntax that podman-compose
# rejects, so use the standard compose labels that both tools set.
compose_container() {
  podman ps -aq --filter "label=com.docker.compose.project=$COMPOSE_PROJECT" \
    --filter "label=com.docker.compose.service=$1" | head -1
}
KUBE_STARTED=0
FS_CTR_CREATED=0
# The manifest that is played: the project file, or a copy naming --image.
KUBE_MANIFEST="deploy/kubernetes/bocka.yaml"
COMPOSE_STARTED=0
RUN_STARTED=0

# ---- output helpers --------------------------------------------------------
pass() { printf 'PASS  %-10s %s\n' "$1" "$2"; }
fail() { printf 'FAIL  %-10s %s\n' "$1" "$2"; FAILS=$((FAILS + 1)); }
skip() { printf 'SKIP  %-10s %s\n' "$1" "$2"; }
# check ID DESCRIPTION CMD...  (the command succeeds = PASS)
check() {
  local id="$1" desc="$2"; shift 2
  if "$@" >"$WORK/check.out" 2>&1; then pass "$id" "$desc"
  else fail "$id" "$desc  [$(tr '\n' ' ' <"$WORK/check.out" | head -c 300)]"; fi
}

# ---- cleanup ---------------------------------------------------------------
cleanup() {
  local rc=$?
  set +e
  if [ "$COMPOSE_STARTED" = 1 ] && [ "${#COMPOSE[@]}" -gt 0 ]; then
    compose down -v --remove-orphans >/dev/null 2>&1
  fi
  if [ "$KUBE_STARTED" = 1 ]; then
    podman kube down --force "$KUBE_MANIFEST" >/dev/null 2>&1
    podman pod rm -f "$KUBE_POD" >/dev/null 2>&1
    podman volume rm -f "$KUBE_VOLUME" >/dev/null 2>&1
  fi
  if [ "$RUN_STARTED" = 1 ]; then
    podman rm -f "$RUN_CTR" "$BAD_CTR" >/dev/null 2>&1
    podman volume rm -f "$RUN_VOLUME" >/dev/null 2>&1
  fi
  if [ "$FS_CTR_CREATED" = 1 ]; then podman rm -f "$FS_CTR" >/dev/null 2>&1; fi
  rm -rf "$WORK"
  exit "$rc"
}
trap cleanup EXIT

# ---- HTTP helpers ----------------------------------------------------------
http_code() { curl -s -o /dev/null -w '%{http_code}' --max-time 10 "$1" || true; }
# "CODE /path" of a GET (no redirect following); location is reduced to its path.
get_status() {
  local base="$1" path="$2" out
  out="$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' --max-time 10 "$base$path" || true)"
  echo "${out/$base/}"
}
wait_health() { # base [seconds]
  local i
  for ((i = 0; i < ${2:-120}; i++)); do
    [ "$(http_code "$1/healthz")" = 200 ] && return 0
    sleep 1
  done
  return 1
}
# listeners CTR: the TCP ports that something listens on in the container's network, one
# "ADDRESS:PORT" in the kernel's hexadecimal form per line.
listeners() {
  local pid
  pid="$(app_pid "$1")"
  awk '$4 == "0A" { print $2 }' "/proc/$pid/net/tcp" "/proc/$pid/net/tcp6" | sort -u
}
# port_checks WHERE CTR PUBLISHED: the app's port is the only one open in the container,
# and it is published as PUBLISHED ("ADDRESS:PORT") only.
port_checks() {
  local got
  got="$(listeners "$2" 2>&1 || true)"
  [ "$got" = 00000000:0BB8 ] && pass DP001-A1 "$1: nothing but the app's port 3000 is open in the container" \
    || fail DP001-A1 "$1: open in the container: '$(tr '\n' ' ' <<<"$got")', expected 00000000:0BB8 (3000) only"
  got="$(podman port "$2" 2>&1 || true)"
  [ "$got" = "3000/tcp -> $3" ] && pass DP001-A3 "$1: published on $3 only" \
    || fail DP001-A3 "$1: published as '$(tr '\n' ' ' <<<"$got")', expected 3000/tcp -> $3"
}

# ---- the data file in its volume -------------------------------------------
# data_file VOLUME: the content of the data file.
data_file() { podman volume export "$1" | tar -xO --wildcards '*bocka.redb'; }
# in_data VOLUME TEXT: succeeds if the data file has TEXT. Records are stored as JSON.
in_data() { data_file "$1" | grep -aF -e "$2" >/dev/null; }
# volume_checks WHERE VOLUME: the volume holds the data file and nothing else, and only the
# app may read it.
volume_checks() {
  local list
  list="$(podman volume export "$2" 2>&1 | tar -tv --numeric-owner 2>&1 | grep -v '^d' || true)"
  if [[ "$list" =~ ^-rw-------\ +10001/[0-9]+\ .*bocka\.redb$ ]] && [ "$(wc -l <<<"$list")" = 1 ]; then
    pass DP001-A2 "$1: the volume holds only bocka.redb, mode 0600, owner 10001"
  else fail DP001-A2 "$1: expected only bocka.redb with -rw------- of 10001 in the volume, found: $(tr '\n' ' ' <<<"$list")"; fi
}
# has_task BASE TOKEN TITLE: the backup, which needs the session, has a task with this title.
has_task() {
  curl -s --max-time 20 -H "Cookie: session=$2" "$1/settings/backup.json" >"$WORK/backup.json" || true
  grep -qE "\"title\": *\"$3\"" "$WORK/backup.json"
}
# private_pages WHERE BASE TOKEN TITLE: with the session the pages answer 200, may not be
# stored, are made in the browser and have no text of the task TITLE, which exists. Without
# it they lead to /login.
private_pages() {
  local where="$1" base="$2" token="$3" title="$4" path t bad=""
  has_task "$base" "$token" "$title" || bad+=" no task $title to look for;"
  for path in / '/?view=all' /settings /templates; do
    t="$(curl -s -D "$WORK/page.hdr" -o "$WORK/page.html" -w '%{http_code}' --max-time 20 -H "Cookie: session=$token" "$base$path" || true)"
    [ "$t" = 200 ] || bad+=" $path gave $t;"
    tr -d '\r' <"$WORK/page.hdr" | grep -qix 'cache-control: private, no-store' || bad+=" $path is not private, no-store;"
    grep -q '<html[^>]* data-sync' "$WORK/page.html" || bad+=" $path is not a page of the app;"
    ! grep -qF -e "$title" "$WORK/page.html" || bad+=" $path has the title of a task;"
    t="$(get_status "$base" "$path")"
    case "$t" in "3"??" /login") ;; *) bad+=" $path without a session gave '$t';" ;; esac
  done
  [ -z "$bad" ] && pass APP010-A1 "$where: /, /settings and /templates have no task, are private, no-store and need the session" \
    || fail APP010-A1 "$where:$bad"
}
# still_there WHERE BASE TOKEN: the setup, the session and the task are still there.
still_there() {
  local t
  t="$(get_status "$2" /)"
  case "$t" in "3"??" /login") pass DP001-A6 "$1: the password is still set ($t)" ;; *) fail DP001-A6 "$1: GET / gave '$t', expected a redirect to /login" ;; esac
  check DP001-A6 "$1: the session and the task are still there" has_task "$2" "$3" smoke-task
}

# Completes /setup over HTTP as the browser form does; prints the session token.
http_setup() { # base
  local base="$1" html action fields args=() f hdr
  html="$(curl -s --max-time 20 "$base/setup")"
  action="$(grep -o '/api/setup[0-9A-Za-z_]*' <<<"$html" | head -1)"
  [ -n "$action" ] || { echo "no setup form action in /setup" >&2; return 1; }
  fields="$(grep -o '<input[^>]*name="[^"]*"' <<<"$html" | grep -o 'name="[^"]*"' | sed 's/name="//;s/"$//')"
  for f in $fields; do
    case "$f" in
      username) args+=(--data-urlencode "username=owner") ;;
      password|repeat) args+=(--data-urlencode "$f=$PASSWORD") ;;
    esac
  done
  hdr="$(curl -s -D - -o /dev/null --max-time 30 -H "Origin: $base" -H 'Accept: text/html' \
    "${args[@]}" "$base$action")"
  grep -qi '^location: /$' <(tr -d '\r' <<<"$hdr") \
    || { echo "setup did not redirect to /: $(head -3 <<<"$hdr" | tr '\r\n' '  ')" >&2; return 1; }
  tr -d '\r' <<<"$hdr" | sed -n 's/^[Ss]et-[Cc]ookie: session=\([^;]*\).*/\1/p' | head -1
}
# sync_post BASE TOKEN VERSION DEVICE FILE CURSOR OPS: one request of a device; FILE and
# CURSOR are JSON. The answer is in sync.json; prints its status.
sync_post() {
  curl -s -o "$WORK/sync.json" -w '%{http_code}' --max-time 20 -H "Origin: $1" -H 'Content-Type: application/json' \
    -H "Cookie: session=$2" --data-binary "{\"version\":\"$3\",\"device\":\"$4\",\"file\":$5,\"cursor\":$6,\"done\":0,\"now\":$(date +%s%6N),\"zone\":\"UTC\",\"ops\":[$7]}" \
    "$1/sync" || true
}
# sync_change BASE TOKEN OP: a new device gets everything and then sends the change OP, the
# JSON of src/sync/op.rs. Succeeds if the server made the change; sync.json has its answer.
sync_change() {
  local device file cursor op code
  device="$(cat /proc/sys/kernel/random/uuid)"
  code="$(sync_post "$1" "$2" "$APP_VERSION" "$device" null null "")"
  file="$(grep -oE '"file":"[^"]+"' "$WORK/sync.json" | head -1 | cut -d: -f2 || true)"
  cursor="$(grep -oE '"cursor":\{[^}]*\}' "$WORK/sync.json" | head -1 | cut -d: -f2- || true)"
  [ "$code" = 200 ] && [ -n "$file" ] && [ -n "$cursor" ] || { echo "the first sync gave $code"; return 1; }
  op="$(sed 's/[\\"]/\\&/g' <<<"$3")"
  code="$(sync_post "$1" "$2" "$APP_VERSION" "$device" "$file" "$cursor" \
    "{\"seq\":1,\"at\":$(date +%s%6N),\"zone\":\"UTC\",\"seed\":\"$(cat /proc/sys/kernel/random/uuid)\",\"op\":\"$op\"}")"
  [ "$code" = 200 ] && grep -qF '"done":1,"refused":[]' "$WORK/sync.json" && return 0
  echo "the change was not made: $code $(grep -oE '"done":[0-9]+,"refused":\[[^]]*\]' "$WORK/sync.json" || true)"
  return 1
}
# create_task_op TITLE: the change that creates a task.
create_task_op() { printf '{"CreateTask":{"title":"%s","due_date":"","start_date":"","view":"all"}}' "$1"; }
http_create_task() { sync_change "$1" "$2" "$(create_task_op "$3")"; } # base token title
# version_checks WHERE BASE TOKEN: the app has the version of the checkout: it only syncs with
# devices of its own version.
version_checks() {
  local device t other
  device="$(cat /proc/sys/kernel/random/uuid)"
  t="$(sync_post "$2" "$3" "$APP_VERSION" "$device" null null "")"
  other="$(sync_post "$2" "$3" "0.0.0-other" "$device" null null "")"
  [ "$t $other" = "200 409" ] && pass APP010 "$1: /sync takes version $APP_VERSION and refuses another" \
    || fail APP010 "$1: /sync gave $t to version $APP_VERSION and $other to another, expected 200 and 409"
}

# ---- log search (AU002-A5, AU006-A6, AU007-A5) -----------------------------
# Every value that must not be in a log is a line "kind<TAB>value" in this file.
SECRETS="$WORK/secrets.tsv"
NEW_PASSWORD="$(rand)"
# remember KIND VALUE: adds a value to the search. An empty one is a failure: it
# would mean that the value was not read, so that it is not searched for.
remember() {
  if [ -n "$2" ]; then printf '%s\t%s\n' "$1" "$2" >>"$SECRETS"
  else fail AU002-A5 "no value to search the logs for: $1"; fi
}
# kinds_in FILE: prints the kinds of all remembered values found in FILE.
kinds_in() {
  local kind value
  while IFS=$'\t' read -r kind value; do
    if grep -qaiF -e "$value" "$1"; then echo "$kind"; fi
  done <"$SECRETS"
}
# remember_session NAME TOKEN: the token and its SHA-256 as hex, as base64 (as it is
# stored) and as a byte list (Rust debug output). The data file must hold that hash, or the search is for the
# wrong value.
remember_session() {
  local hex key
  # The key of the stored session.
  key="$(printf '%s' "$2" | sha256sum | cut -d' ' -f1 | tr -d '\n' | sed 's/../\\x&/g' | xargs -0 printf '%b' | base64 | tr '+/' '-_' | tr -d '=\n')"
  hex="$(printf '%s' "$2" | sha256sum | cut -d' ' -f1)"
  in_data "$KUBE_VOLUME" "$key" || fail AU002-A5 "the data file does not hold the SHA-256 of the $1 token"
  remember "$1 token" "$2"
  remember "$1 token hash" "$hex"
  remember "$1 token hash (base64)" "$key"
  remember "$1 token hash (bytes)" \
    "$(printf '%s' "$2" | sha256sum | cut -d' ' -f1 | sed 's/../0x& /g' | xargs printf '%d, ' | sed 's/, $//')"
}
# remember_password_hash NAME: the digest part of the stored argon2 hash. The file may still
# have an older hash in unused space, so this is every one that isn't remembered yet.
remember_password_hash() {
  local digest new=""
  # shellcheck disable=SC2016
  for digest in $(data_file "$KUBE_VOLUME" | grep -aoE '\$argon2id\$[A-Za-z0-9+/=,$]+' | sed 's/.*\$//' | sort -u); do
    if ! grep -qF -e "$digest" "$SECRETS"; then remember "$1" "$digest"; new=1; fi
  done
  [ -n "$new" ] || fail AU002-A5 "no value to search the logs for: $1"
}
# remember_push_key: the private key for notifications, which the data file has (TK006).
remember_push_key() {
  remember "private push key" "$(data_file "$KUBE_VOLUME" | grep -aoE '"private":"[^"]+"' | head -1 | cut -d'"' -f4 || true)"
}
# function_path BASE TOKEN NAME: the address of a server function. It ends in a number made by
# the build, which the delivered WebAssembly file has. Digits that follow it there by chance
# are cut off one by one, until the address exists: a GET is then not allowed (405).
function_path() {
  local wasm path i
  if [ ! -s "$WORK/app.wasm" ]; then
    wasm="$(curl -s --max-time 20 "$1/login" | grep -o '/pkg/[^"]*\.wasm' | head -1 || true)"
    [ -z "$wasm" ] || curl -sf --max-time 60 --compressed -o "$WORK/app.wasm" "$1$wasm" || true
  fi
  path="$(LC_ALL=C grep -oa "/api/$3[0-9][0-9]*" "$WORK/app.wasm" 2>/dev/null | head -1 || true)"
  for ((i = 0; i < 8 && ${#path} > 0; i++)); do
    [ "$(curl -s -o /dev/null -w '%{http_code}' --max-time 10 -H "Cookie: session=$2" "$1$path" || true)" = 405 ] && { echo "$path"; return 0; }
    path="${path%?}"
  done
}
# form BASE FUNCTION TOKEN FIELD=VALUE...: posts to a server function as a form of the
# browser does; prints the path it redirects to. NEW_TOKEN_FILE gets the new session token,
# if the answer sets one. The login form is in the HTML of its page.
NEW_TOKEN_FILE="$WORK/new-token"
form() {
  local base="$1" name="$2" token="$3" action f args=()
  shift 3
  : >"$NEW_TOKEN_FILE"
  if [ "$name" = login ]; then
    action="$(curl -s --max-time 20 "$base/login" | grep -o "/api/login[0-9][0-9]*" | head -1 || true)"
  else action="$(function_path "$base" "$token" "$name")"; fi
  [ -n "$action" ] || { echo "no address of $name"; return 0; }
  for f in "$@"; do args+=(--data-urlencode "$f"); done
  curl -s -D "$WORK/form.hdr" -o /dev/null --max-time 30 -X POST -H "Origin: $base" -H 'Accept: text/html' \
    -H "Cookie: session=$token" "${args[@]}" "$base$action" || true
  tr -d '\r' <"$WORK/form.hdr" | sed -n 's/^[Ss]et-[Cc]ookie: session=\([^;]*\).*/\1/p' | head -1 >"$NEW_TOKEN_FILE"
  tr -d '\r' <"$WORK/form.hdr" | sed -n 's/^[Ll]ocation: //p' | head -1
}
# answered ID DESCRIPTION EXPECTED ACTUAL: the request led to the expected page
# (EXPECTED may end in *).
answered() {
  # shellcheck disable=SC2254
  case "$4" in $3) pass "$1" "$2" ;; *) fail "$1" "$2: led to '$4', expected '$3'" ;; esac
}
# save_description BASE TOKEN TITLE TEXT: a device describes the task TITLE; the text is then
# in the data file. The handle of the task is in the answer that sync.json still has.
save_description() {
  local task
  task="$(grep -oE "\"table\":\"tasks\",\"key\":\"[0-9a-f-]{36}\",\"text\":\"\{[^}]*$3" "$WORK/sync.json" | tail -1 | cut -d'"' -f8 || true)"
  [ -n "$task" ] || { echo "the answer has no task with the title"; return 1; }
  sync_change "$1" "$2" "{\"UpdateTaskDescription\":{\"task\":\"$task\",\"description\":\"$4\"}}" || return 1
  in_data "$KUBE_VOLUME" "$4" || { echo "the description is not in the data file"; return 1; }
}
# is_refused BASE TOKEN OP: a device sends a change that the rules don't allow.
is_refused() {
  ! sync_change "$1" "$2" "$3" >/dev/null || { echo "the change was made"; return 1; }
  grep -qE '"done":1,"refused":\[\{"seq":1,"code":"[a-z_]+"\}\]' "$WORK/sync.json"
}
# use_app BASE TOKEN: everything that handles a secret or the owner's text, with the
# session TOKEN of the setup. Two wrong passwords, far below the login limit (10).
use_app() {
  local base="$1" token="$2" to title synced description rejected wrong wrong_current
  wrong="$(rand)"; wrong_current="$(rand)"; title="title$(rand)"; synced="synced$(rand)"; description="description$(rand)"; rejected="rejected$(rand)"
  remember "owner password" "$PASSWORD"
  remember "wrong login password" "$wrong"
  remember "wrong current password" "$wrong_current"
  remember "new password" "$NEW_PASSWORD"
  # shellcheck disable=SC2016
  remember "argon2 hash" '$argon2'
  remember "task title" "$title"
  remember "task title of a device" "$synced"
  remember "task description" "$description"
  remember "rejected input" "$rejected"
  remember_password_hash "first password digest"
  remember_push_key
  remember_session "setup session" "$token"

  answered AU002-A5 "log search: a login with a wrong password is refused" '/login?error=invalid' \
    "$(form "$base" login '' username=owner "password=$wrong")"
  answered AU002-A5 "log search: login" / "$(form "$base" login '' username=owner "password=$PASSWORD")"
  token="$(cat "$NEW_TOKEN_FILE")"
  remember_session "login session" "$token"
  answered AU007-A5 "log search: a password change with a wrong current password is refused" '/settings?error=current_wrong' \
    "$(form "$base" change_password "$token" username=owner "current=$wrong_current" "password=$NEW_PASSWORD" "repeat=$NEW_PASSWORD")"
  answered AU007-A5 "log search: password change" '/settings?notice=password_changed' \
    "$(form "$base" change_password "$token" username=owner "current=$PASSWORD" "password=$NEW_PASSWORD" "repeat=$NEW_PASSWORD")"
  token="$(cat "$NEW_TOKEN_FILE")"
  remember_session "changed session" "$token"
  remember_password_hash "second password digest"

  answered AU002-A5 "log search: create a task" '/?view=all' \
    "$(form "$base" create_task "$token" "title=$title" due_date= start_date= view=all)"
  check AU002-A5 "log search: a device creates a task" http_create_task "$base" "$token" "$synced"
  check AU002-A5 "log search: a device saves a description" save_description "$base" "$token" "$synced" "$description"
  private_pages kube "$base" "$token" "$synced"
  check AU002-A5 "log search: both tasks are in the backup" bash -c "grep -q '$title' '$WORK/backup.json' && grep -q '$synced' '$WORK/backup.json'"
  # Longer than a title may be, and a backup file that is not JSON.
  to="$(form "$base" create_task "$token" "title=$rejected$(printf 'x%.0s' {1..300})" "due_date=$rejected" start_date= view=all)"
  answered AU002-A5 "log search: an invalid task is refused" '/?view=all&error=*' "$to"
  check AU002-A5 "log search: an invalid task of a device is refused" is_refused "$base" "$token" \
    "$(create_task_op "$rejected$(printf 'x%.0s' {1..300})")"
  to="$(sync_post "$base" "$token" "$APP_VERSION" "$rejected" null null "\"$rejected\"")"
  [ "$to" = 400 ] && pass AU002-A5 "log search: a malformed request of a device is refused" \
    || fail AU002-A5 "log search: a malformed request to /sync gave $to, expected 400"
  to="$(curl -s -o /dev/null -w '%{redirect_url}' --max-time 30 -H "Origin: $base" -H "Cookie: session=$token" \
    -F "password=$NEW_PASSWORD" -F "file={\"$rejected\": $rejected;filename=backup.json" "$base/settings/restore" || true)"
  answered AU002-A5 "log search: an invalid backup file is refused" '/settings?error=*' "${to#"$base"}"
  answered AU002-A5 "log search: logout" /login "$(form "$base" logout "$token" endpoint=)"
}
# save_logs RUN: keeps the log of the app; waits for the app's last line.
save_logs() {
  local i
  for ((i = 0; i < 10; i++)); do
    podman logs "$KUBE_APP" >"$WORK/app.$1.log" 2>&1 || true
    grep -q 'logout: session existed=true' "$WORK/app.$1.log" && break
    sleep 1
  done
}
# has_lines FILE TEXT...: every text is in FILE; prints the missing ones.
has_lines() {
  local file="$1" text missing=0; shift
  for text in "$@"; do grep -qF -e "$text" "$file" || { echo "missing: $text"; missing=1; }; done
  return "$missing"
}
# search_logs: the saved logs hold the expected lines and none of the values. The
# search itself is tried first: each value planted in a copy of the log is found.
search_logs() {
  local kind value found missed="" n=0 run
  for run in 1 2; do
    check AU002-A5 "app log $run has the expected lines" has_lines "$WORK/app.$run.log" \
      "listening on" "login ok" "login failed (invalid)" "logout: session existed=true"
  done
  check AU007-A5 "app log 1 has the lines of setup and password change" has_lines "$WORK/app.1.log" \
    "setup completed" "password change refused (current_wrong)" "password changed"
  check AU002-A5 "app log 1 has the lines of the sync" has_lines "$WORK/app.1.log" \
    "sync: made=1 older=0 refused=0" "sync: change refused: code=" "sync refused: malformed request"
  while IFS=$'\t' read -r kind value; do
    n=$((n + 1))
    { cat "$WORK/app.1.log"; printf 'planted: "%s".\n' "$value"; } >"$WORK/planted.log"
    grep -qxF -e "$kind" <<<"$(kinds_in "$WORK/planted.log")" || missed+="$kind, "
  done <"$SECRETS"
  if [ "$n" -gt 0 ] && [ -z "$missed" ]; then pass AU002-A5 "the log search finds each of the $n values when planted"
  else fail AU002-A5 "the log search does not find planted values ($n tried): ${missed%, }"; fi
  for n in app.1:"app log before the restart" app.2:"app log after the restart"; do
    found="$(kinds_in "$WORK/${n%%:*}.log" | paste -sd, -)"
    [ -z "$found" ] && pass AU002-A5 "no password, token, hash or task text in the ${n#*:}" \
      || fail AU002-A5 "the ${n#*:} contains: $found"
  done
}

# ---- host-side process inspection (the app image has no shell) -------------
# app_pid CTR: prints the host PID of the container's main process.
app_pid() { podman container inspect --format '{{.State.Pid}}' "$1"; }
# proc_uids CTR: prints the real, effective, saved and filesystem UIDs of the
# container's main process as seen inside the container: the host /proc status
# values mapped back through the process's uid_map (works rootful and rootless).
proc_uids() {
  local pid
  pid="$(app_pid "$1")"
  [ -n "$pid" ] && [ "$pid" != 0 ] || { echo "no PID for $1" >&2; return 1; }
  awk 'NR == FNR { lo[NR] = $1; out[NR] = $2; cnt[NR] = $3; n = NR; next }
       /^Uid:/ { s = ""
         for (f = 2; f <= 5; f++) { u = $f; m = "unmapped(" u ")"
           for (i = 1; i <= n; i++) if (u >= out[i] && u < out[i] + cnt[i]) { m = lo[i] + u - out[i]; break }
           s = s (f > 2 ? " " : "") m }
         print s }' "/proc/$pid/uid_map" "/proc/$pid/status"
}
# proc_field CTR FIELD: prints FIELD (CapEff, NoNewPrivs, ...) of the container's main process.
proc_field() {
  local pid
  pid="$(app_pid "$1")"
  awk -v f="$2:" '$1 == f { print $2 }' "/proc/$pid/status"
}
# root_mount_opts CTR: prints the mount options of / in the container's mount namespace.
root_mount_opts() {
  local pid
  pid="$(app_pid "$1")"
  awk '$5 == "/" { print $6 }' "/proc/$pid/mountinfo" | tail -1
}
# no_sa_token CTR: succeeds when no Kubernetes service-account path is mounted
# in the container or listed in its mounts.
no_sa_token() {
  local pid mounts
  pid="$(app_pid "$1")"
  if grep -q 'kubernetes.io' "/proc/$pid/mountinfo"; then echo "mountinfo: $(grep 'kubernetes.io' "/proc/$pid/mountinfo")"; return 1; fi
  mounts="$(podman container inspect --format '{{range .Mounts}}{{.Destination}} {{end}}' "$1")"
  if grep -q 'serviceaccount\|kubernetes.io' <<<"$mounts"; then echo "mounts: $mounts"; return 1; fi
  # The path itself, through the process's root (needs the user namespace when rootless).
  if podman unshare test -e "/proc/$pid/root/var/run/secrets/kubernetes.io/serviceaccount/token" 2>/dev/null \
     || podman unshare test -e "/proc/$pid/root/run/secrets/kubernetes.io/serviceaccount/token" 2>/dev/null; then
    echo "token file exists"; return 1
  fi
  return 0
}
# process_checks LABEL CTR: non-root, read-only root, no capabilities, no_new_privs.
process_checks() {
  local where="$1" ctr="$2" uids opts cap nnp ro
  uids="$(proc_uids "$ctr" 2>&1 || true)"
  if [ "$uids" = "10001 10001 10001 10001" ]; then pass DP001-A5 "$where: app process UIDs (real/eff/saved/fs) are 10001"
  else fail DP001-A5 "$where: app process UIDs are '$uids', expected 10001 x4"; fi
  opts="$(root_mount_opts "$ctr" 2>&1 || true)"
  ro="$(podman container inspect --format '{{.HostConfig.ReadonlyRootfs}}' "$ctr" 2>&1 || true)"
  if [[ ",$opts," == *,ro,* ]] && [ "$ro" = true ]; then
    pass DP001-A5 "$where: app root filesystem is read-only (mount '$opts', ReadonlyRootfs=$ro)"
  else fail DP001-A5 "$where: app root filesystem not read-only (mount '$opts', ReadonlyRootfs=$ro)"; fi
  cap="$(proc_field "$ctr" CapEff 2>&1 || true)"
  nnp="$(proc_field "$ctr" NoNewPrivs 2>&1 || true)"
  if [ "$cap" = 0000000000000000 ] && [ "$nnp" = 1 ]; then
    pass DP001-A5 "$where: app has no capabilities and no_new_privs (CapEff $cap, NoNewPrivs $nnp)"
  else fail DP001-A5 "$where: app CapEff '$cap', NoNewPrivs '$nnp' (expected 0000000000000000 and 1)"; fi
}

# ---- the user guide at /doc (DOC001) ---------------------------------------
# guide_page MD: the built page of docs/MD, as Jekyll names it: `permalink: /` is
# index.html, any other file its name with .html (installation/index.md stays index).
guide_page() {
  local md="$1"
  if sed -n '2,/^---$/p' "docs/$md" | grep -qx 'permalink: /'; then echo index.html
  else echo "${md%.md}.html"; fi
}
# guide_files_check DIR: every .md file under docs/ has its page in DIR, with the
# footer of this version and the link back to the app.
guide_files_check() {
  local dir="$1" md page n=0 bad=""
  while IFS= read -r md; do
    page="$(guide_page "$md")"; n=$((n + 1))
    if [ ! -f "$dir/$page" ]; then bad+=" $md:missing($page)"; continue; fi
    grep -qF "Documentation for Bocka version $APP_VERSION</p>" "$dir/$page" || bad+=" $md:no-version"
    grep -q '<a href="/"[^>]*> *Back to Bocka *</a>' "$dir/$page" || bad+=" $md:no-way-back"
  done < <(cd docs && find . -name '*.md' | sed 's#^\./##' | sort)
  [ "$n" -gt 0 ] && [ -z "$bad" ] && echo "$n pages" || { echo "$n files,$bad"; return 1; }
}
# guide_image_checks DIR: the guide in the image (extracted to DIR).
guide_image_checks() {
  local dir="$1"
  check DOC001-A4 "image has the guide with a page for every docs/*.md, each with version $APP_VERSION and Back to Bocka" \
    guide_files_check "$dir"
  check DOC001-A4 "image guide has its search data and scripts (search-data.json, just-the-docs.js, lunr.min.js)" \
    bash -c "test -s '$dir/assets/js/search-data.json' && test -s '$dir/assets/js/just-the-docs.js' && test -s '$dir/assets/js/vendor/lunr.min.js'"
  check DOC001-A4 "image guide has no Markdown, CNAME, _config.yml or Gemfile" \
    bash -c "! find '$dir' \\( -name '*.md' -o -name CNAME -o -name '_config.yml' -o -name 'Gemfile*' \\) | grep -q ."
  check DOC001-A1 "image guide has no symbolic links (the file service would follow them)" \
    bash -c "test -d '$dir' && ! find '$dir' -type l | grep -q ."
  check DOC001-A2 "image guide pages have no inline script (other than JSON-LD data), event handler or javascript: link" \
    bash -c "test -d '$dir' && ! grep -rhoiE '<script( [^>]*)?>[^<]|<script( [^>]*)?>\$| on[a-z]+=|javascript:' --include='*.html' '$dir' | grep -viE 'application/ld\\+json' | grep -q ."
  check DOC001-A5 "image has no Ruby, gem or bundler" \
    bash -c "! grep -E '(^|/)(ruby|gem|bundle|bundler|jekyll)\$|(^|/)usr/local/bundle/' '$WORK/fs.list'"
}
# guide_http_checks WHERE BASE TOKEN: /doc over HTTP with and without a login.
guide_http_checks() {
  local where="$1" base="$2" token="$3" t body
  t="$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' --max-time 10 -H "Cookie: session=$token" "$base/doc" || true)"
  t="${t/$base/}"
  case "$t" in "3"??" /doc/") pass DOC001 "$where: /doc leads to /doc/ after login ($t)" ;; *) fail DOC001 "$where: /doc after login gave '$t', expected a redirect to /doc/" ;; esac
  body="$(curl -s -w '\n%{http_code}' --max-time 10 -H "Cookie: session=$token" "$base/doc/" || true)"
  if [ "${body##*$'\n'}" = 200 ] && grep -qF "Documentation for Bocka version $APP_VERSION</p>" <<<"$body"; then
    pass DOC001-A4 "$where: /doc/ answers 200 after login with version $APP_VERSION"
  else fail DOC001-A4 "$where: /doc/ after login gave ${body##*$'\n'} without 'Documentation for Bocka version $APP_VERSION'"; fi
  t="$(curl -s -o /dev/null -w '%{http_code} %{content_type}' --max-time 10 -H "Cookie: session=$token" "$base/doc/assets/js/search-data.json" || true)"
  case "$t" in "200 application/json"*) pass DOC001 "$where: the search data answers 200 ($t)" ;; *) fail DOC001 "$where: the search data gave '$t'" ;; esac
  t="$(curl -s -D - -o /dev/null --max-time 10 -H "Cookie: session=$token" "$base/doc/tasks.html" | tr -d '\r' | grep -i '^content-security-policy:' || true)"
  case "$t" in *"script-src 'self';"*"style-src 'self' 'unsafe-inline';"*) pass DOC001-A2 "$where: a guide page has the guide's policy" ;;
    *) fail DOC001-A2 "$where: a guide page's policy is '$t'" ;; esac
  for t in /doc/ /doc/tasks.html; do
    body="$(curl -s -w '\n%{http_code} %{redirect_url}' --max-time 10 "$base$t" || true)"
    case "${body##*$'\n'}" in
      "3"??" $base/login") if grep -qF "$APP_VERSION" <<<"${body%$'\n'*}"; then fail DOC001-A3 "$where: $t logged out tells the version"
                          else pass DOC001-A3 "$where: $t logged out leads to /login without the guide"; fi ;;
      *) fail DOC001-A3 "$where: $t logged out gave '${body##*$'\n'}'" ;;
    esac
  done
}

# ---- scenario-independent checks ------------------------------------------
image_checks() {
  local user hist envs cmd ep lbl v k
  user="$(podman image inspect --format '{{.Config.User}}' "$IMAGE")"
  case "$user" in ""|0|root|0:*|root:*) fail DP001-A5 "image default user is '$user' (root)" ;;
    *) pass DP001-A5 "image default user is '$user' (not root)" ;; esac
  case "$user" in 10001|10001:10001) pass PB001-A4 "image user is numeric 10001 ('$user')" ;;
    *) fail PB001-A4 "image user is '$user', expected 10001:10001" ;; esac
  cmd="$(podman image inspect --format '{{json .Config.Cmd}}' "$IMAGE")"
  ep="$(podman image inspect --format '{{json .Config.Entrypoint}}' "$IMAGE")"
  if [ "$cmd" = '["bocka"]' ] && { [ "$ep" = null ] || [ "$ep" = '[]' ]; }; then
    pass PB001-A4 "image starts bocka directly in exec form (Cmd $cmd, Entrypoint $ep)"
  else fail PB001-A4 "image Cmd $cmd / Entrypoint $ep: expected [\"bocka\"] without a wrapper"; fi

  # Filesystem listing of the image, from the host (no tools in the image).
  if podman container exists "$FS_CTR"; then
    fail PB001-A4 "container $FS_CTR already exists; refusing to touch it (filesystem checks not run)"
  elif FS_CTR_CREATED=1 && podman create --name "$FS_CTR" "$IMAGE" >/dev/null 2>"$WORK/fs.err" \
       && podman export "$FS_CTR" | tar -t >"$WORK/fs.list" 2>>"$WORK/fs.err"; then
    # Directories keep their trailing slash, so `name$` patterns only match files and links.
    sed -i 's#^\./##' "$WORK/fs.list"
    podman export "$FS_CTR" | tar -tv --numeric-owner >"$WORK/fs.long" 2>>"$WORK/fs.err" || true
    # The user guide's files, for guide_image_checks (DOC001).
    mkdir -p "$WORK/image"
    podman export "$FS_CTR" | tar -x -C "$WORK/image" app/site/doc 2>>"$WORK/fs.err" || true
    podman rm -f "$FS_CTR" >/dev/null 2>&1 && FS_CTR_CREATED=0
    check PB001-A4 "image filesystem listed from the host ($(wc -l <"$WORK/fs.list") entries)" test -s "$WORK/fs.list"
    check PB001-A4 "image contains the binary and the site (usr/local/bin/bocka, app/site)" \
      bash -c "grep -qx 'usr/local/bin/bocka' '$WORK/fs.list' && grep -qx 'app/site/' '$WORK/fs.list'"
    check PB001-A4 "image has no shell (sh, bash, dash, ash, busybox, zsh, ksh, mksh, fish, csh, tcsh)" \
      bash -c "! grep -E '(^|/)(sh|bash|dash|ash|busybox|zsh|ksh|mksh|fish|csh|tcsh|rbash)\$' '$WORK/fs.list'"
    check PB001-A4 "image has no /bin/sh, /bin/bash, /bin/busybox" \
      bash -c "! grep -xE '(usr/)?bin/(sh|bash|busybox)' '$WORK/fs.list'"
    check PB001-A4 "image has no package manager (apt, apt-get, dpkg, apk, yum, dnf, microdnf, rpm, pip)" \
      bash -c "! grep -E '(^|/)(apt|apt-get|aptitude|dpkg|dpkg-deb|apk|yum|dnf|microdnf|rpm|pip|pip3)\$' '$WORK/fs.list'"
    check PB001-A4 "image has no common tools (coreutils, find, awk, curl, wget, nc)" \
      bash -c "! grep -E '(^|/)s?bin/(ls|cat|id|env|find|awk|gawk|sed|grep|curl|wget|nc|ncat|touch|cp|mv|rm|chmod|su|sudo|perl|python3?)\$' '$WORK/fs.list'"
    check DP001-A2 "image contains no .env file" \
      bash -c "! grep -E '(^|/)\\.env(\\.[^/]*)?\$' '$WORK/fs.list' | grep -v '\\.envrc\$'"
    check DP001-A2 "image has no /src, no /app/.env, no project sources (Cargo.toml, *.rs, .git)" \
      bash -c "! grep -E '^(src|app/src|app/\\.env)(/|\$)|(^|/)(Cargo\\.toml|Cargo\\.lock|\\.git)(/|\$)|\\.rs\$' '$WORK/fs.list'"
    check DP001-A5 "image contains no cargo/rustc/rustup or toolchain directories" \
      bash -c "! grep -E '(^|/)(cargo|rustc|rustup|cargo-leptos)\$|^(usr/local/cargo|usr/local/rustup|root/\\.cargo|root/\\.rustup)(/|\$)' '$WORK/fs.list'"
    check DP001-A2 "image contains no data file" bash -c "! grep -E '\\.redb\$' '$WORK/fs.list'"
    check DP001-A2 "image has an empty /data for the volume, owned by 10001" \
      bash -c "test \"\$(grep -c '^data/' '$WORK/fs.list')\" = 1 && grep -qE '^drwxr-xr-x +10001/10001 .* data/\$' '$WORK/fs.long'"
    check DP001-A2 "image has no target/ build directory" \
      bash -c "! grep -E '(^|/)target/(release|debug)(/|\$)' '$WORK/fs.list'"
    guide_image_checks "$WORK/image/app/site/doc"
  else
    fail PB001-A4 "could not list the image filesystem: $(tr '\n' ' ' <"$WORK/fs.err" | head -c 300)"
  fi

  hist="$(podman history --no-trunc --format '{{.CreatedBy}}' "$IMAGE" 2>&1)"
  if grep -qi 'POSTGRES_PASSWORD=\|DATABASE_URL=postgres' <<<"$hist"; then
    fail DP001-A2 "image history contains a password or DATABASE_URL value"
  else pass DP001-A2 "image history contains no password or DATABASE_URL value"; fi
  if grep -qiE 'DOCKERHUB_TOKEN|GITHUB_TOKEN|GHCR_TOKEN|--build-arg|ghp_[A-Za-z0-9]|dckr_pat_' <<<"$hist"; then
    fail PB001-A6 "image history mentions a registry token or a build argument"
  else pass PB001-A6 "image history has no registry token and no build argument"; fi
  envs="$(podman image inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$IMAGE")"
  if grep -qi 'PASSWORD\|DATABASE_URL\|TOKEN' <<<"$envs"; then
    fail DP001-A2 "image Env contains PASSWORD, TOKEN or DATABASE_URL"
  else pass DP001-A2 "image Env contains no PASSWORD, TOKEN or DATABASE_URL"; fi

  if grep -q '^DATA_FILE=' <<<"$envs"; then
    fail DP001-A6 "image Env sets DATA_FILE: without a volume the data would be lost with the container"
  else pass DP001-A6 "image Env has no DATA_FILE"; fi

  # PB001-A7: OCI labels (only the release workflow sets them).
  if [ "$EXPECT_LABELS" = 1 ]; then
    for k in source revision version; do
      v="$(podman image inspect --format "{{index .Labels \"org.opencontainers.image.$k\"}}" "$IMAGE" 2>/dev/null || true)"
      case "$k:$v" in
        source:https://*/*) pass PB001-A7 "label org.opencontainers.image.source=$v" ;;
        revision:*) if [[ "$v" =~ ^[0-9a-f]{40}$ ]]; then pass PB001-A7 "label org.opencontainers.image.revision=$v"
                    else fail PB001-A7 "label org.opencontainers.image.revision is '$v', expected a 40-hex commit SHA"; fi ;;
        version:?*) pass PB001-A7 "label org.opencontainers.image.version=$v" ;;
        *) fail PB001-A7 "label org.opencontainers.image.$k is '$v' (missing or malformed)" ;;
      esac
    done
  else
    lbl="$(podman image inspect --format '{{json .Labels}}' "$IMAGE" 2>/dev/null || true)"
    skip PB001-A7 "OCI labels not required (local build; pass --expect-labels): $lbl"
  fi

  check DP001-A7 "base images are pinned to a version (Containerfile, compose, manifest)" \
    bash -c "! grep -hE '(image: |FROM ).*:latest' Containerfile compose.yaml deploy/kubernetes/bocka.yaml"
  check DP001-A2 "compose and the manifests have no database, password or Secret" \
    bash -c "! grep -niE 'POSTGRES_|DATABASE_URL|image:.*postgres|password: *[^ ]|kind: Secret|secretKeyRef' compose.yaml deploy/kubernetes/*.yaml"
}

build_image() {
  if [ "$SKIP_BUILD" = 1 ]; then
    if podman image exists "$IMAGE"; then pass DP001-IMG "reusing existing image $IMAGE (--skip-build)"
    else fail DP001-IMG "--skip-build but image $IMAGE does not exist"; return 1; fi
  else
    if podman build -f Containerfile -t "$IMAGE" . >"$WORK/build.log" 2>&1; then
      pass DP001-IMG "image builds from the checkout ($IMAGE)"
    else
      fail DP001-IMG "image build failed; last lines: $(tail -5 "$WORK/build.log" | tr '\n' ' ')"; return 1
    fi
  fi
}

# ---- Kubernetes via podman kube play --------------------------------------
kube_checks() {
  local base="http://127.0.0.1:$KUBE_PORT" token t0 secs state t out
  if podman pod exists "$KUBE_POD" || podman container exists "$KUBE_APP" || podman volume exists "$KUBE_VOLUME"; then
    fail DP001-KUBE "a pod $KUBE_POD, container $KUBE_APP or volume $KUBE_VOLUME already exists; refusing to touch it"
    return
  fi
  if [ "$IMAGE" != "localhost/bocka:dev" ]; then
    # The manifest names localhost/bocka:dev; play a copy that names the image under test.
    sed "s#image: localhost/bocka:dev\$#image: $IMAGE#" deploy/kubernetes/bocka.yaml >"$WORK/bocka.yaml"
    KUBE_MANIFEST="$WORK/bocka.yaml"
  fi
  if grep -qx "          image: $IMAGE" "$KUBE_MANIFEST"; then pass DP001-KUBE "manifest plays the image under test ($IMAGE)"
  else fail DP001-KUBE "manifest $KUBE_MANIFEST does not name $IMAGE"; return; fi
  KUBE_STARTED=1
  if podman kube play --publish "127.0.0.1:$KUBE_PORT:3000" "$KUBE_MANIFEST" >"$WORK/play.log" 2>&1; then
    pass DP001-KUBE "podman kube play of the manifest"
  else
    fail DP001-KUBE "kube play failed: $(tail -5 "$WORK/play.log" | tr '\n' ' ')"; return
  fi
  if wait_health "$base" 150; then pass DP001-KUBE "pod ready: /healthz answers 200"
  else fail DP001-KUBE "/healthz did not answer 200 within 150 s; $(podman ps -a --filter pod=$KUBE_POD --format '{{.Names}}={{.Status}}' | tr '\n' ' ')"; return; fi
  state="$(podman ps --filter "pod=$KUBE_POD" --format '{{if not .IsInfra}}{{.Names}}{{end}}' | sed '/^$/d')"
  [ "$state" = "$KUBE_APP" ] && pass DP001-KUBE "the pod has one container, $KUBE_APP" \
    || fail DP001-KUBE "containers in the pod: '$(tr '\n' ' ' <<<"$state")', expected $KUBE_APP only"
  t="$(get_status "$base" /)"
  case "$t" in
    "3"??" /setup") pass DP001-A8 "GET / redirects to /setup on a fresh instance ($t)" ;;
    *) fail DP001-A8 "GET / on a fresh instance gave '$t', expected a redirect to /setup" ;;
  esac

  # A5: privileges, inspected from the host (the distroless app has no shell)
  process_checks kube "$KUBE_APP"
  check DP001-A5 "no service account token mounted in app" no_sa_token "$KUBE_APP"
  podman container inspect --format '{{.ImageName}}' "$KUBE_APP" >"$WORK/kimg" 2>&1 || true
  check PB001-A4 "kube app container runs the image under test" grep -qx "$IMAGE" "$WORK/kimg"

  port_checks kube "$KUBE_APP" "127.0.0.1:$KUBE_PORT"
  volume_checks kube "$KUBE_VOLUME"

  # A6: data survives a pod restart; setup + task over HTTP
  if token="$(http_setup "$base")" && [ -n "$token" ]; then pass DP001-A6 "setup completed over HTTP (form action + Origin)"
  else fail DP001-A6 "setup over HTTP failed"; return; fi
  guide_http_checks kube "$base" "$token"
  version_checks kube "$base" "$token"
  check DP001-A6 "kube: a device creates a task with /sync" http_create_task "$base" "$token" smoke-task
  check DP001-A6 "the task is in the backup" has_task "$base" "$token" smoke-task
  check DP001-A6 "the task is in the data file of the volume" in_data "$KUBE_VOLUME" '"smoke-task"'
  t="$(get_status "$base" /)"
  case "$t" in *"/setup") fail DP001-A6 "after setup GET / still redirects to /setup ($t)" ;; *) pass DP001-A6 "after setup GET / does not redirect to /setup ($t)" ;; esac

  # AU002-A5, AU006-A6, AU007-A5: use the app; the logs go away with the pod.
  use_app "$base" "$token"
  save_logs 1

  podman kube down "$KUBE_MANIFEST" >"$WORK/down.log" 2>&1 || true
  if podman pod exists "$KUBE_POD"; then fail DP001-A6 "pod still exists after kube down"; else pass DP001-A6 "kube down removed the pod"; fi
  podman volume exists "$KUBE_VOLUME" && pass DP001-A6 "volume $KUBE_VOLUME kept by kube down (no --force)" \
    || fail DP001-A6 "volume $KUBE_VOLUME was deleted by plain kube down"
  if podman kube play --publish "127.0.0.1:$KUBE_PORT:3000" "$KUBE_MANIFEST" >"$WORK/play2.log" 2>&1 \
     && wait_health "$base" 150; then
    pass DP001-A6 "pod restarts with the same volume"
  else fail DP001-A6 "pod did not come back: $(tail -5 "$WORK/play2.log" | tr '\n' ' ')"; return; fi
  t="$(get_status "$base" /)"
  case "$t" in "3"??" /login") pass DP001-A6 "after restart setup is still done ($t)" ;; *) fail DP001-A6 "after restart GET / gave '$t', expected a redirect to /login" ;; esac
  volume_checks "kube after the restart" "$KUBE_VOLUME"

  # A second log after the restart (the throttle counts 3 failures by now, of 10).
  t="$(rand)"; remember "wrong login password 2" "$t"
  answered AU002-A5 "log search: a wrong login after the restart is refused" '/login?error=invalid' \
    "$(form "$base" login '' username=owner "password=$t")"
  answered AU002-A5 "log search: login after the restart" / \
    "$(form "$base" login '' username=owner "password=$NEW_PASSWORD")"
  token="$(cat "$NEW_TOKEN_FILE")"
  remember_session "session after the restart" "$token"
  check DP001-A6 "task survives the restart" has_task "$base" "$token" smoke-task
  answered AU002-A5 "log search: logout after the restart" /login \
    "$(form "$base" logout "$token" endpoint=)"

  # reset-password through exec
  if out="$(podman exec "$KUBE_APP" bocka reset-password 2>&1)" && grep -q 'Password cleared' <<<"$out"; then
    pass DP001-OPS "reset-password works through podman exec (kube)"
  else fail DP001-OPS "reset-password via exec failed: $(tr '\n' ' ' <<<"$out" | head -c 300)"; fi
  t="$(get_status "$base" /)"
  case "$t" in *"/setup") pass DP001-OPS "after reset-password GET / redirects to /setup" ;; *) fail DP001-OPS "after reset-password GET / gave '$t'" ;; esac
  if grep -qF -e "$PASSWORD" -e "$NEW_PASSWORD" <<<"${out:-}"; then
    fail DP001-A2 "reset-password output contains a password"
  fi

  # graceful stop
  t0=$SECONDS
  podman stop "$KUBE_APP" >/dev/null 2>&1 || true
  secs=$((SECONDS - t0))
  [ "$secs" -lt 8 ] && pass DP001-STOP "app container stops in ${secs}s (< 8 s, no SIGKILL wait)" \
    || fail DP001-STOP "app container took ${secs}s to stop (SIGTERM not handled? default timeout is 10 s)"
  state="$(podman container inspect --format '{{.State.ExitCode}}' "$KUBE_APP" 2>/dev/null || echo '?')"
  [ "$state" = 0 ] && pass DP001-STOP "app exit code 0 after SIGTERM" || fail DP001-STOP "app exit code after SIGTERM is $state (137 = killed)"

  # Last, so that the second log holds everything up to the stop.
  save_logs 2
  search_logs
}

# ---- Compose ---------------------------------------------------------------
detect_compose() {
  if podman compose version >/dev/null 2>&1; then COMPOSE=(podman compose)
  elif docker compose version >/dev/null 2>&1; then COMPOSE=(docker compose)
  elif podman-compose --version >/dev/null 2>&1; then COMPOSE=(podman-compose)
  elif docker-compose version >/dev/null 2>&1; then COMPOSE=(docker-compose)
  else COMPOSE=(); fi
}

compose_checks() {
  local base="http://127.0.0.1:$COMPOSE_PORT" ctr token t out
  detect_compose
  if [ "${#COMPOSE[@]}" -eq 0 ]; then
    skip DP001-COMPOSE "no compose tool (podman compose / docker compose / podman-compose / docker-compose): all compose checks skipped"
    return
  fi
  if podman volume exists "$COMPOSE_VOLUME" || [ -n "$(compose_container app)" ]; then
    fail DP001-COMPOSE "a container or volume of the project $COMPOSE_PROJECT already exists; refusing to touch it"
    return
  fi
  # compose.yaml needs no settings; these only move the port away from 3000.
  printf 'APP_PORT=%s\n' "$COMPOSE_PORT" >"$WORK/compose.env"
  printf 'services:\n  app:\n    image: %s\n' "$IMAGE" >"$WORK/image.yaml"

  COMPOSE_STARTED=1
  unset APP_BIND TRUST_PROXY VAPID_CONTACT APP_PORT
  if compose up -d --no-build >"$WORK/c1.log" 2>&1; then
    pass DP001-COMPOSE "compose up without any setting but the port"
  else fail DP001-COMPOSE "compose up failed: $(tail -5 "$WORK/c1.log" | tr '\n' ' ')"; return; fi
  if wait_health "$base" 60; then pass DP001-COMPOSE "/healthz answers 200"; else fail DP001-COMPOSE "/healthz not 200 within 60 s"; return; fi
  t="$(get_status "$base" /)"
  case "$t" in "3"??" /setup") pass DP001-A8 "GET / redirects to /setup ($t)" ;; *) fail DP001-A8 "GET / gave '$t'" ;; esac

  ctr="$(compose_container app)"
  podman container inspect --format '{{.ImageName}}' "$ctr" >"$WORK/cimg" 2>&1 || true
  check PB001-A4 "compose runs the image under test" grep -qx "$IMAGE" "$WORK/cimg"
  t="$(podman ps -a --filter "label=com.docker.compose.project=$COMPOSE_PROJECT" --format '{{.Names}}' | wc -l)"
  [ "$t" = 1 ] && pass DP001-COMPOSE "the project has one container" || fail DP001-COMPOSE "the project has $t containers, expected 1"
  process_checks compose "$ctr"
  port_checks compose "$ctr" "127.0.0.1:$COMPOSE_PORT"
  volume_checks compose "$COMPOSE_VOLUME"

  if token="$(http_setup "$base")" && [ -n "$token" ]; then pass DP001-A6 "setup completed over HTTP"
  else fail DP001-A6 "setup over HTTP failed"; return; fi
  guide_http_checks compose "$base" "$token"
  version_checks compose "$base" "$token"
  check DP001-A6 "compose: a device creates a task with /sync" http_create_task "$base" "$token" smoke-task
  check DP001-A6 "the task is in the backup" has_task "$base" "$token" smoke-task
  private_pages compose "$base" "$token" smoke-task

  compose down >"$WORK/c2.log" 2>&1 || true
  [ -z "$(compose_container app)" ] && pass DP001-A6 "compose down removed the container" || fail DP001-A6 "the container is still there after compose down"
  podman volume exists "$COMPOSE_VOLUME" \
    && pass DP001-A6 "volume kept by compose down (no -v)" || fail DP001-A6 "volume $COMPOSE_VOLUME gone after compose down"
  if compose up -d --no-build >"$WORK/c3.log" 2>&1 && wait_health "$base" 60; then
    pass DP001-A6 "the app comes back after down + up"
  else fail DP001-A6 "the app did not come back: $(tail -5 "$WORK/c3.log" | tr '\n' ' ')"; return; fi
  still_there "compose, after down + up" "$base" "$token"

  if out="$(compose exec -T app bocka reset-password 2>&1)" && grep -q 'Password cleared' <<<"$out"; then
    pass DP001-OPS "reset-password works through compose exec"
  else fail DP001-OPS "reset-password via compose exec failed: $(tr '\n' ' ' <<<"$out" | head -c 300)"; fi
}

# ---- podman run, as in the user guide --------------------------------------
# guide_commands FILE: the commands of the first code block of docs/installation/FILE,
# without comments and with one command per line.
guide_commands() {
  sed -n '/^```bash$/,/^```$/p' "docs/installation/$1" | sed '1d;/^```$/,$d' | sed ':a;/\\$/{N;s/ *\\\n */ /;ta}' | sed '/^$/d'
}
# refuses DESCRIPTION TEXT OPTIONS...: a container started with OPTIONS stops by itself
# within 20 seconds, with an error and TEXT in its log. Leaves the log in bad.log.
refuses() {
  local desc="$1" text="$2" rc=0; shift 2
  timeout 20 podman run --name "$BAD_CTR" --user 10001 --read-only --cap-drop ALL \
    --security-opt no-new-privileges "$@" "$IMAGE" >"$WORK/bad.log" 2>&1 || rc=$?
  podman rm -f -t 0 "$BAD_CTR" >/dev/null 2>&1 || true
  if [ "$rc" = 124 ]; then fail DP001-A6 "$desc: it keeps running"
  elif [ "$rc" = 0 ] || [ "$rc" -ge 125 ]; then fail DP001-A6 "$desc: exit status $rc: $(tr '\n' ' ' <"$WORK/bad.log" | head -c 300)"
  elif ! grep -qF -e "$text" "$WORK/bad.log"; then fail DP001-A6 "$desc: the log does not say '$text': $(tr '\n' ' ' <"$WORK/bad.log" | head -c 300)"
  elif grep -q 'listening on' "$WORK/bad.log"; then fail DP001-A6 "$desc: it had started to listen"
  else pass DP001-A6 "$desc: it stops (status $rc) and says '$text'"; fi
}
run_checks() {
  local base="http://127.0.0.1:$RUN_PORT" create start t token old
  if podman container exists "$RUN_CTR" || podman container exists "$BAD_CTR" || podman volume exists "$RUN_VOLUME"; then
    fail DP001-RUN "a container $RUN_CTR or $BAD_CTR or a volume $RUN_VOLUME already exists; refusing to touch it"
    return
  fi
  t="$(guide_commands docker.md | sed 's/^docker /podman /')"
  if [ -n "$t" ] && [ "$t" = "$(guide_commands podman.md)" ]; then pass DP001-RUN "docker.md has the same commands as podman.md"
  else fail DP001-RUN "the commands of docs/installation/docker.md differ from those of podman.md"; fi
  # Every name of the user's own Bocka is replaced, and it is checked before anything runs.
  guide_commands podman.md | sed -e "s/bocka-data/$RUN_VOLUME/g" -e "s/--name bocka /--name $RUN_CTR /" \
    -e "s/127\.0\.0\.1:3000:/127.0.0.1:$RUN_PORT:/" -e "s#docker\.io/j0ffe/bocka:[a-z0-9.]*#$IMAGE#" >"$WORK/run.sh"
  create="$(sed -n 1p "$WORK/run.sh")"; start="$(sed -n 2p "$WORK/run.sh")"
  if [ "$(wc -l <"$WORK/run.sh")" = 2 ] && [ "$create" = "podman volume create $RUN_VOLUME" ] \
     && [[ "$start" == "podman run -d --name $RUN_CTR "*" -p 127.0.0.1:$RUN_PORT:3000 -v $RUN_VOLUME:/data "*" $IMAGE" ]]; then
    pass DP001-RUN "podman.md has the two expected commands"
  else fail DP001-RUN "the commands of docs/installation/podman.md are not as expected; not run: $(tr '\n' ';' <"$WORK/run.sh")"; return; fi
  read -ra create <<<"$create"; read -ra start <<<"$start"

  RUN_STARTED=1
  if "${create[@]}" >"$WORK/r1.log" 2>&1 && "${start[@]}" >>"$WORK/r1.log" 2>&1 && wait_health "$base" 60; then
    pass DP001-RUN "the commands of podman.md start Bocka: /healthz answers 200"
  else fail DP001-RUN "the commands of podman.md failed: $(tail -5 "$WORK/r1.log" | tr '\n' ' ')$(podman logs "$RUN_CTR" 2>&1 | tail -3 | tr '\n' ' ')"; return; fi
  process_checks run "$RUN_CTR"
  port_checks run "$RUN_CTR" "127.0.0.1:$RUN_PORT"
  volume_checks run "$RUN_VOLUME"
  if token="$(http_setup "$base")" && [ -n "$token" ]; then pass DP001-A6 "run: setup completed over HTTP"
  else fail DP001-A6 "run: setup over HTTP failed"; return; fi
  guide_http_checks run "$base" "$token"
  version_checks run "$base" "$token"
  check DP001-A6 "run: a device creates a task with /sync" http_create_task "$base" "$token" smoke-task
  check DP001-A6 "run: the task is in the backup" has_task "$base" "$token" smoke-task
  private_pages run "$base" "$token" smoke-task

  # Killed right after the change: what the app has answered must be in the file.
  podman kill "$RUN_CTR" >/dev/null 2>&1 || true
  podman start "$RUN_CTR" >/dev/null 2>&1 || true
  wait_health "$base" 60 || true
  still_there "run, after a kill" "$base" "$token"
  podman restart "$RUN_CTR" >/dev/null 2>&1 || true
  wait_health "$base" 60 || true
  still_there "run, after a restart" "$base" "$token"
  podman rm -f "$RUN_CTR" >/dev/null 2>&1 || true
  "${start[@]}" >"$WORK/r2.log" 2>&1 || true
  wait_health "$base" 60 || true
  still_there "run, in a new container on the same volume" "$base" "$token"
  podman rm -f "$RUN_CTR" >/dev/null 2>&1 || true

  # Starts that must fail rather than run without saving.
  refuses "without DATA_FILE" "DATA_FILE must be set" -v "$RUN_VOLUME:/data"
  old="$(rand)"
  refuses "with the settings of version 0.4 only" "download a backup in the settings of the old version" \
    -e POSTGRES_USER=todo -e "POSTGRES_PASSWORD=$old" -e POSTGRES_DB=todo -e POSTGRES_HOST=localhost
  check DP001-A2 "with the settings of version 0.4 only: the log has no password" bash -c "! grep -qF '$old' '$WORK/bad.log'"
  refuses "without a volume" "cannot open the data file" -e DATA_FILE=/data/bocka.redb
  refuses "with a volume that is read-only" "cannot open the data file" -e DATA_FILE=/data/bocka.redb -v "$RUN_VOLUME:/data:ro"
  # A folder of the host belongs to root in the container.
  mkdir "$WORK/host-folder"
  refuses "with a folder of another owner" "cannot open the data file" -e DATA_FILE=/data/bocka.redb -v "$WORK/host-folder:/data:Z"
  check DP001-A6 "none of these starts changed the volume" in_data "$RUN_VOLUME" '"smoke-task"'
}

# ---- main ------------------------------------------------------------------
START=$SECONDS
command -v podman >/dev/null || { echo "podman is required" >&2; exit 2; }
command -v curl >/dev/null || { echo "curl is required" >&2; exit 2; }

if build_image; then
  image_checks
  if [ "$ONLY" != image ]; then
    case "$ONLY" in ""|run) run_checks ;; esac
    case "$ONLY" in ""|kube) kube_checks ;; esac
    case "$ONLY" in ""|compose) compose_checks ;; esac
  fi
fi

echo
echo "Finished in $((SECONDS - START)) s with $FAILS failure(s)."
[ "$FAILS" -eq 0 ]
