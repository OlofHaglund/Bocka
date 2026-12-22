---
title: Build from source
nav_order: source
parent: Installation
---

# Build from source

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

The user guide inside Bocka is built separately, in a container. Skip this if you don't need it: the guide is also on this website.

```bash
sudo dnf install -y podman
scripts/docs.sh
cargo leptos build --release
```

Run Bocka

```bash
DATABASE_URL="postgres://$USER@localhost/bocka?host=/run/postgresql" \
LEPTOS_SITE_ROOT=target/site \
LEPTOS_SITE_ADDR=127.0.0.1:3000 \
./target/release/bocka
```
