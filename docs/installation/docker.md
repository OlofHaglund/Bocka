---
title: Run with Docker
parent: Installation
nav_order: container
---

# Run with Docker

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
