# TODO-list

TODO-list web application (working name, will be renamed later), built with
[Leptos](https://leptos.dev) (Rust, server-side rendering with hydration),
[axum](https://github.com/tokio-rs/axum) and PostgreSQL via
[sqlx](https://github.com/launchbadge/sqlx).

## Status

Empty project shell: a placeholder page, a `/healthz` endpoint and database
migrations wired up. No features yet; they will be added as use cases.

## Prerequisites

- Rust via [rustup](https://rustup.rs). `rust-toolchain.toml` selects stable
  with the `wasm32-unknown-unknown` target.
- [cargo-leptos](https://github.com/leptos-rs/cargo-leptos):
  `cargo install --locked cargo-leptos`
- [sqlx-cli](https://github.com/launchbadge/sqlx/tree/main/sqlx-cli) for
  migrations: `cargo install --locked sqlx-cli --no-default-features --features rustls,postgres`
- `podman` for the development/test database.

## Setup

```bash
cp .env.example .env
$EDITOR .env          # set POSTGRES_PASSWORD (letters and digits only)
scripts/db.sh up      # start Postgres on 127.0.0.1:5432
```

`.env` is git-ignored. Both the script and the app refuse to start while the
`change-me` placeholder password is still set.

## Run

```bash
cargo leptos watch    # dev server with live reload: http://127.0.0.1:3000
cargo leptos build --release
```

Pending migrations run automatically when the server starts.

## Database

```bash
scripts/db.sh up | down | status | logs | psql | backup
sqlx migrate add <name>   # create migrations/<timestamp>_<name>.sql
sqlx migrate run          # apply manually (uses DATABASE_URL from .env)
```

`down` keeps the `todo-list-db` volume. To wipe the data:
`podman volume rm todo-list-db`. Backups go to `backups/` (git-ignored,
owner-only).

## Tests and checks

```bash
cargo test --features ssr
cargo clippy --features ssr --all-targets
cargo clippy --lib --features hydrate --target wasm32-unknown-unknown
cargo fmt --check
```

## Configuration

| Variable | Used by | Purpose |
|---|---|---|
| `DATABASE_URL` | app, sqlx-cli | Postgres connection string (required) |
| `POSTGRES_USER`, `POSTGRES_PASSWORD`, `POSTGRES_DB`, `DB_PORT` | `scripts/db.sh` | Dev database container |
| `LEPTOS_SITE_ADDR` | app | Listen address; default `127.0.0.1:3000` |

## Production (Kubernetes)

Not set up yet. The plan: the app runs in Kubernetes, Postgres runs outside
the cluster. Set `LEPTOS_SITE_ADDR=0.0.0.0:3000` in the container, pass
`DATABASE_URL` from a Kubernetes Secret and use `/healthz` for the probes.

## Security notes

- The dev server and the dev database bind to `127.0.0.1` only.
- Never commit `.env` or `backups/`.
- The dev container's database user is a superuser. In production, use a
  dedicated user that owns only this app's database, and require TLS
  (`?sslmode=verify-full` in `DATABASE_URL`).
- `Config` redacts `DATABASE_URL` in debug output; keep secrets out of logs.
