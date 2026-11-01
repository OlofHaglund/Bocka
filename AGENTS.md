# TODO-list

## TODO

Refer to todo.md for list of features to be implemented.

## Project Summary

TODO-list web application (working name, will be renamed later). Leptos 0.8 (Rust, SSR + hydration) on axum, PostgreSQL through sqlx. Postgres runs as a podman container in development and testing, and outside Kubernetes in production. Currently an empty shell; features are described as use cases in the design document.

## Layout

- `Cargo.toml`: dependencies, `ssr`/`hydrate` features and cargo-leptos settings.
- `src/main.rs`: server entry point (config, database, axum routes).
- `src/lib.rs`: module list and the browser (`hydrate`) entry point.
- `src/app.rs`: Leptos UI: HTML shell, router and pages.
- `src/config.rs`: environment configuration (secrets redacted in debug output).
- `src/db.rs`: Postgres pool and migrations.
- `src/health.rs`: `/healthz` endpoint for Kubernetes probes.
- `migrations/`: sqlx SQL migrations, applied on server start.
- `scripts/db.sh`: podman wrapper for the dev/test Postgres (`up`, `down`, `status`, `logs`, `psql`, `backup`).
- `style/main.css`, `public/`: stylesheet and static assets.
- `.env.example`: configuration template (copy to `.env`, git-ignored).
- `README.md`: setup, run commands, dependencies, and required configuration.
- `todo.md`: features to be implemented.

## Roles to Use

Default to the Project Team Lead role

- **Project Team Lead:** [[Project Team Lead]] `~/Documents/PKMS/00 - Rota/Roles/Project Team Lead.md`
- **Developer role:** [[Developer]] `~/Documents/PKMS/00 - Rota/Roles/Developer.md`
- **Abuse Case Analyst:** [[Abuse-Case-Analyst]] `~/Documents/PKMS/00 - Rota/Roles/Abuse-Case-Analyst.md`

## Working Guidelines

- Keep changes small and reversible.
- Match existing coding conventions and file layout.
- `README.md`: setup, run commands, dependencies, and required configuration.
- `AGENTS.md`: how Rota should work in this project, cross-links to Rota, and workflow or maintenance rules.

## Verification

- `cargo test --features ssr`
- `cargo clippy --features ssr --all-targets` and `cargo clippy --lib --features hydrate --target wasm32-unknown-unknown`
- `cargo fmt --check`

## Expected Outputs

- Clear implementation plan when changes are non-trivial.
- Changes summarized with files touched and why.
- Tests run or suggested.
- README and relevant documentation is documented.
