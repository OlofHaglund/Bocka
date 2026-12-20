---
title: Podman on Debian
parent: Installation
nav_order: container
---

# Bocka on Debian with Podman

This will run Bocka containers on Debian with Podman.

**Requires Debian 13 (trixie) or newer**

## Prepare Debian

We recommend starting off by configuring automatic upgrades so the server doesn't go unpatched.

```
sudo apt update && sudo apt install -y unattended-upgrades
sudo dpkg-reconfigure unattended-upgrades
```
[wiki.debian.org/PeriodicUpdates](https://wiki.debian.org/PeriodicUpdates)

Install dependencies needed.

```
sudo apt update && sudo apt install -y podman passt uidmap dbus-user-session systemd-container openssl
```

`systemd-container` provides `machinectl`. If you switch to the Bocka user from another account, use `sudo machinectl shell <user>@` instead of `su`, so that `systemctl --user` works.

## Install Bocka

Create the environment file for Bocka.

```bash
mkdir -p ~/.config/bocka
cat > ~/.config/bocka/bocka.env <<EOF
POSTGRES_USER=todo
POSTGRES_PASSWORD=$(openssl rand -hex 24)
POSTGRES_DB=todo
TRUST_PROXY=false
EOF
chmod 600 ~/.config/bocka/bocka.env
```

Then we create systemd files for the containers so they autostart.

```bash
mkdir -p ~/.config/containers/systemd
```

```bash
cat > ~/.config/containers/systemd/bocka.pod <<'EOF'
[Pod]
PodName=bocka
PublishPort=127.0.0.1:3000:3000

[Install]
WantedBy=default.target
EOF
```

```bash
cat > ~/.config/containers/systemd/bocka-postgres.container <<'EOF'
[Unit]
Description=Bocka database

[Container]
ContainerName=bocka-postgres
Pod=bocka.pod
Image=docker.io/library/postgres:17-alpine
Exec=postgres -c listen_addresses=localhost
EnvironmentFile=%h/.config/bocka/bocka.env
Volume=bocka-pgdata:/var/lib/postgresql/data
NoNewPrivileges=true
AutoUpdate=registry

[Service]
Restart=always

[Install]
WantedBy=default.target
EOF
```

```bash
cat > ~/.config/containers/systemd/bocka-app.container <<'EOF'
[Unit]
Description=Bocka
Requires=bocka-postgres.service
After=bocka-postgres.service

[Container]
ContainerName=bocka-app
Pod=bocka.pod
Image=docker.io/j0ffe/bocka:latest
EnvironmentFile=%h/.config/bocka/bocka.env
User=10001
ReadOnly=true
DropCapability=ALL
NoNewPrivileges=true
AutoUpdate=registry

[Service]
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
EOF
```

We want to have the service survive if we log out.

```bash
sudo loginctl enable-linger "$USER"
loginctl show-user "$USER" --property=Linger   # should say Linger=yes
```

Now we can start the app. Podman should automatically pull the images from Docker Hub.

```bash
systemctl --user daemon-reload
systemctl --user start bocka-pod
systemctl --user status bocka-app
```

`AutoUpdate=registry` only takes effect when Podman's auto-update timer is enabled. Turn it on so the containers are updated to the newest images daily:

```bash
systemctl --user enable --now podman-auto-update.timer
```

The timer runs every day at midnight (server time), with a random delay of up to 15 minutes. If the server was off at that time, the update runs after the next start.

To update right away, run this as the user that runs Bocka:

```bash
podman auto-update
```

Add `--dry-run` to only check whether there are new images.

Verify that Bocka is running on http://localhost:3000
```bash
curl -v http://localhost:3000
```

For a first time installation you should see a 307 Temporary Redirect.

If the plan is to only use Bocka locally you can stop here and go to http://localhost:3000/setup for setting a password and start using the application. Use Firefox or Chrome for this: browsers built on WebKit, such as Safari and GNOME Web, don't keep you logged in without HTTPS.

## Make Bocka Public

Before starting this you should have access to a domain that you can point towards the server.

This is an example of making it public with Caddy. Replace todo.example.com with your own domain.

```bash
sudo apt install caddy
sudo tee /etc/caddy/Caddyfile <<'EOF'
todo.example.com {
    reverse_proxy 127.0.0.1:3000
}
EOF
sudo systemctl reload caddy
```

Change `TRUST_PROXY=true` in `~/.config/bocka/bocka.env`

```bash
systemctl --user restart bocka-app
```

### TLS

Caddy will request a TLS certificate for you and handle all renewals. The domain's DNS must point to the server first. If you set up Caddy before pointing the domain to the server, you need to reload Caddy.

```
sudo systemctl reload caddy
```

For requesting TLS certificates Caddy needs to have port 80/tcp and port 443/tcp open.
