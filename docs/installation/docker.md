---
title: Run with Docker
parent: Installation
nav_order: container
---

# Run with Docker

Create a volume for your data and start Bocka.

```bash
docker volume create bocka-data

docker run -d --name bocka --restart unless-stopped \
  -p 127.0.0.1:3000:3000 -v bocka-data:/data \
  -e DATA_FILE=/data/bocka.redb -e TRUST_PROXY=false \
  --user 10001:10001 --read-only --cap-drop ALL \
  --security-opt no-new-privileges \
  docker.io/j0ffe/bocka:main
```

Open http://localhost:3000 and choose a password. All your data is in the volume `bocka-data`: if you delete it, your tasks are gone.

Do you have Bocka 0.4 or older? Then follow [Move from version 0.4](move.md) instead.
