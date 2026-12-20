#!/usr/bin/env bash
# Manage the development/test Postgres container with podman.
# Usage: scripts/db.sh {up|down|status|logs|psql|backup|test}
# `test [ARGS]` runs `cargo test --features ssr [ARGS]` with a database of its own.
set -euo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Override with DB_CTR/DB_VOLUME to use another container (e.g. one made before the rename).
DB_CTR="${DB_CTR:-bocka-db}"
DB_VOLUME="${DB_VOLUME:-bocka-db}"
DB_IMAGE="docker.io/library/postgres:17-alpine"

# die MESSAGE: print an error to stderr and exit non-zero.
die() {
  echo "error: $*" >&2
  exit 1
}

# require_alnum NAME: fail unless variable NAME is non-empty letters/digits.
# The values are embedded in DATABASE_URL, where symbols would need escaping.
require_alnum() {
  local name="$1"
  [[ -n "${!name:-}" ]] || die "$name must be set in .env"
  [[ "${!name}" != change-me* ]] || die "placeholder $name still set in .env; choose a real one"
  [[ "${!name}" =~ ^[A-Za-z0-9]+$ ]] || die "$name must contain letters and digits only"
}

# load_env: source .env from the project root and apply defaults.
# Fails if .env is missing or still contains the placeholder password.
load_env() {
  [[ -f "$PROJECT_ROOT/.env" ]] || die ".env not found; run: cp .env.example .env and edit it"
  set -a
  # shellcheck disable=SC1091
  source "$PROJECT_ROOT/.env"
  set +a
  DB_PORT="${DB_PORT:-5432}"
  require_alnum POSTGRES_USER
  require_alnum POSTGRES_PASSWORD
  require_alnum POSTGRES_DB
}

# wait_for_db: block until pg_isready succeeds (max ~60s). Asks over TCP: during its
# first start Postgres answers on the socket only, and then restarts.
wait_for_db() {
  local i
  for i in $(seq 1 30); do
    if podman exec "$DB_CTR" pg_isready -h 127.0.0.1 -U "$POSTGRES_USER" -d "$POSTGRES_DB" >/dev/null 2>&1; then
      return 0
    fi
    sleep 2
  done
  die "postgres did not become ready"
}

# cmd_up: idempotently create/start the database container.
cmd_up() {
  load_env
  podman volume exists "$DB_VOLUME" || podman volume create "$DB_VOLUME" >/dev/null
  if podman container exists "$DB_CTR"; then
    podman start "$DB_CTR" >/dev/null
  else
    podman run -d --name "$DB_CTR" -p "127.0.0.1:${DB_PORT}:5432" \
      -e POSTGRES_USER="$POSTGRES_USER" -e POSTGRES_PASSWORD="$POSTGRES_PASSWORD" \
      -e POSTGRES_DB="$POSTGRES_DB" \
      -v "$DB_VOLUME:/var/lib/postgresql/data" "$DB_IMAGE" >/dev/null
  fi
  wait_for_db
  echo "Postgres running at 127.0.0.1:${DB_PORT} (database '$POSTGRES_DB')"
}

# cmd_down: stop and remove the container; the data volume is kept.
cmd_down() {
  if podman container exists "$DB_CTR"; then
    podman stop "$DB_CTR" >/dev/null
    podman rm "$DB_CTR" >/dev/null
    echo "Container removed; volume '$DB_VOLUME' kept."
  else
    echo "Container not present."
  fi
}

# cmd_status: show container state.
cmd_status() {
  podman ps -a --filter "name=^${DB_CTR}\$"
}

# cmd_logs [ARGS]: follow database logs (extra args go to podman logs).
cmd_logs() {
  podman logs -f "$@" "$DB_CTR"
}

# cmd_psql: open an interactive psql shell in the container.
cmd_psql() {
  load_env
  podman exec -it "$DB_CTR" psql -U "$POSTGRES_USER" "$POSTGRES_DB"
}

# cmd_backup: write a timestamped pg_dump into backups/ (owner-only, as
# dumps will contain account data and password hashes).
cmd_backup() {
  local out
  load_env
  umask 077
  mkdir -p "$PROJECT_ROOT/backups"
  out="$PROJECT_ROOT/backups/bocka-$(date +%Y%m%d-%H%M%S).sql"
  podman exec "$DB_CTR" pg_dump -U "$POSTGRES_USER" "$POSTGRES_DB" >"$out"
  echo "Backup written to $out"
}

# cmd_test [ARGS]: run the tests (extra args go to cargo test) against a throwaway
# Postgres that lives in memory and is removed afterwards, also after Ctrl-C. It never
# writes to disk, which makes the tests about ten times as fast. Needs no .env and
# leaves the development database alone.
cmd_test() {
  local port
  DB_CTR="bocka-test-$$"
  POSTGRES_USER=test
  POSTGRES_DB=test
  trap 'podman rm -f "$DB_CTR" >/dev/null 2>&1 || true' EXIT
  podman run -d --rm --name "$DB_CTR" -p "127.0.0.1::5432" \
    -e POSTGRES_USER=test -e POSTGRES_PASSWORD=test -e POSTGRES_DB=test \
    -e PGDATA=/var/lib/postgresql/memory --tmpfs "/var/lib/postgresql:rw,size=3g" \
    "$DB_IMAGE" -c fsync=off -c synchronous_commit=off -c full_page_writes=off \
    -c max_connections=200 >/dev/null
  wait_for_db
  port="$(podman port "$DB_CTR" 5432/tcp)"
  port="${port##*:}"
  cd "$PROJECT_ROOT"
  DATABASE_URL="postgres://test:test@127.0.0.1:${port}/test" cargo test --features ssr "$@"
}

# main SUBCOMMAND: dispatch to the matching cmd_ function.
main() {
  local cmd="${1:-}"
  shift || true
  case "$cmd" in
    up | down | status | psql | backup) "cmd_$cmd" ;;
    logs | test) "cmd_$cmd" "$@" ;;
    *) die "usage: $0 {up|down|status|logs|psql|backup|test}" ;;
  esac
}

main "$@"
