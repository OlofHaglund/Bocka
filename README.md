# Bocka

Bocka is a heavily opinionated to-do list for everyday life. Designed around the idea that the majority of our tasks are reccuring and our life is not static, we go on vacation, hosts dinners and so on. When everything is set up to your liking it should have low friction in everyday use.

## Installation

Currently only developed and tested for Linux.
The easiest way is to run it with Podman or Docker.

All instructions currently assume hosting it on your own machine, reachable only from local host. To reach it from other devices or the internet a reverse proxy with TLS is needed.

Due to usage of secure cookie the application only works on localhost or over TLS. Browsers built on WebKit, such as Safari and GNOME Web, need TLS on localhost too: without it you can't stay logged in.

On first time setup, the user sets a password for the application.

### Podman installation

Create an environment file for the settings.
```bash
cat > bocka.env <<EOF
POSTGRES_USER=todo
POSTGRES_PASSWORD=$(openssl rand -hex 24)
POSTGRES_DB=todo
TRUST_PROXY=false
EOF
```

Create a Podman pod.
```bash
podman pod create --name bocka -p 127.0.0.1:3000:3000
podman volume create bocka-pgdata

podman run -d --pod bocka --name bocka-postgres --restart unless-stopped \
  --env-file bocka.env -v bocka-pgdata:/var/lib/postgresql/data \
  docker.io/library/postgres:17-alpine postgres -c listen_addresses=localhost


podman run -d --pod bocka --name bocka-app --restart unless-stopped \
  --env-file bocka.env --user 10001 --read-only --cap-drop ALL \
  --security-opt no-new-privileges \
  docker.io/j0ffe/bocka:main
```

### Docker installation.

Create an environment file for the settings.
```bash
cat > bocka.env <<EOF
POSTGRES_USER=todo
POSTGRES_PASSWORD=$(openssl rand -hex 24)
POSTGRES_DB=todo
TRUST_PROXY=false
EOF
```
Create Docker containers.

```bash
docker volume create bocka-pgdata

docker run -d --name bocka-postgres --restart unless-stopped \
  --env-file bocka.env -v bocka-pgdata:/var/lib/postgresql/data \
  -p 127.0.0.1:3000:3000 \
  postgres:17-alpine postgres -c listen_addresses=localhost

docker run -d --name bocka-app --restart unless-stopped \
  --network container:bocka-postgres \
  --env-file bocka.env --user 10001 --read-only --cap-drop ALL \
  --security-opt no-new-privileges \
  docker.io/j0ffe/bocka:main
```

### Build from source

These instructions assume you run Fedora.

```bash
git clone https://github.com/OlofHaglund/Bocka && cd Bocka
```

Install dependencies

```bash
sudo dnf install -y git gcc openssl-devel rustup postgresql-server postgresql
rustup-init -y && source ~/.cargo/env
cargo install --locked cargo-leptos --version 0.3.11
```

Setup PostgreSQL

```bash
sudo postgresql-setup --initdb
sudo systemctl enable --now postgresql
sudo -u postgres createuser "$USER"
sudo -u postgres createdb -O "$USER" bocka
```

Build Bocka

```bash
cargo leptos build --release
```

Run Bocka

```bash
DATABASE_URL="postgres://$USER@localhost/bocka?host=/run/postgresql" \
DATA_FILE=bocka.redb \
LEPTOS_SITE_ROOT=target/site \
LEPTOS_SITE_ADDR=127.0.0.1:3000 \
./target/release/bocka
```

## Documentation

Documention for installation and usage can be found here: [bocka.olofhaglund.name](https://bocka.olofhaglund.name/)

## Development

Setup a development environment (Fedora).

```bash
git clone https://github.com/OlofHaglund/Bocka && cd Bocka
```

Install dependencies

```bash
sudo dnf install -y git gcc openssl-devel rustup podman
rustup-init -y && source ~/.cargo/env
cargo install --locked cargo-leptos --version 0.3.11
cargo install --locked cargo-audit      # optional, for dependency checks
```

On the first build, `rust-toolchain.toml` installs stable Rust with the wasm target, `rustfmt` and `clippy`.

Environment file

```bash
cp .env.example .env
sed -i "s/^POSTGRES_PASSWORD=.*/POSTGRES_PASSWORD=$(openssl rand -hex 24)/" .env
```

Start the development database

```bash
scripts/db.sh up        # Postgres 17 in podman, on 127.0.0.1:5432
scripts/db.sh status
```

Start Bocka

```bash
cargo leptos watch
```

Build the user guide for `/doc` (optional; Jekyll runs in a Ruby container, so only podman is needed). Run it again after changes in `docs/`; `cargo leptos watch` copies it into the site.

```bash
scripts/docs.sh         # docs/ into public/doc (git-ignored)
```

The app is reachable on http://127.0.0.1:3000/ reloads automatically when you change the code.

Migrations run automatically at start. The first build takes several minutes.

Run the checks. Build once first (`cargo leptos build`), and again after changes in `public/`: some tests read the built files in `target/site`.

```bash
scripts/db.sh test                           # all tests, with a temporary database in memory
cargo clippy --features ssr --all-targets
cargo clippy --lib --features hydrate --target wasm32-unknown-unknown
cargo fmt --check
cargo leptos build                           # catches errors clippy misses
```

`scripts/db.sh test` starts a Postgres of its own and removes it afterwards, so it doesn't need `.env` or touch the development database. Add a name to run some of the tests: `scripts/db.sh test tasks::tests::tags`. `cargo test --features ssr` also works, against the development database, but takes about ten times as long.

Test the app in a real browser (Firefox, without a window). It needs the development database, the guide (`scripts/docs.sh`) and a current `cargo leptos build`, and takes about a minute.

```bash
scripts/browser-test.py
```

### Tests by hand

Some things can't be tested automatically: they need a real device, another browser or a push service. Go through them before a release. Phones need an address with HTTPS.

Install the app

- [ ] Android (Chrome): **Add to Home screen** or **Install app**. Bocka opens from its icon, in a window without an address bar.
- [ ] iPhone or iPad (Safari): **Share**, then **Add to Home Screen**. The same.
- [ ] Computer (Chrome or Edge): the install icon in the address bar. The same.
- [ ] In the installed app on a phone: turn on airplane mode and open Bocka. It shows "You are offline". Turn airplane mode off and press **Try again**: your tasks are back.
- [ ] After an update of the server, the installed app shows the new version without being installed again.

Notifications (on a phone and on a computer; on iPhone and iPad only in the installed app)

- [ ] Turn on **Notifications on this device** in the settings. The device asks for permission.
- [ ] Create a task with a reminder a few minutes ahead and close Bocka. The notification arrives, and tapping it opens Bocka.
- [ ] Turn the switch off. The next reminder doesn't arrive on that device.

Use it on a phone

- [ ] Drag a task onto another with a long press on its handle. The page doesn't scroll meanwhile.
- [ ] Create a task with a due date. The keyboard doesn't cover the field you type in.

Other browsers

- [ ] Chrome and Safari: log in, create a task with a date and a tag, open it, edit its description, check it.
