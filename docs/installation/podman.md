---
title: Run with Podman
parent: Installation
nav_order: container
---

# Run with Podman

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
