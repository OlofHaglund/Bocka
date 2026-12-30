---
title: Move from version 0.4
parent: Installation
nav_order: move
---

# Move from version 0.4

Version 0.4 and older kept your data in a Postgres database. Newer versions keep it in one file and need no database. The data is not moved by itself: you download a backup from the old version and restore it in the new one.

What moves: tasks, tags, views, events and templates. What doesn't: your password (you choose one again), logged-in devices, running timers, the choice under **Keep completed tasks**, and which devices get notifications (turn them on again on each device).

## 1. Download a backup

In the old version, open the settings and press **Download backup**.

**Did Bocka update by itself and stop working?** Its log then says that `DATA_FILE` must be set. Your data is still in the database. Start the old version again: change the image from `:latest` or `:main` to `:v0.4.0`, restart, and download the backup.

## 2. Stop the old version

Keep its database for now, in case something goes wrong. These commands remove the containers, not the data.

Podman:

```bash
podman pod rm -f bocka
```

Docker:

```bash
docker rm -f bocka-app bocka-postgres
```

Debian, with systemd:

```bash
systemctl --user stop bocka-pod
rm ~/.config/containers/systemd/bocka.pod
rm ~/.config/containers/systemd/bocka-postgres.container
```

## 3. Start the new version

Follow the instructions for [Podman](podman.md), [Docker](docker.md) or [Debian](debian.md). On Debian you only need to create the environment file and `bocka-app.container` again, and then run the commands that start Bocka. If you had set `TRUST_PROXY=true`, set it again.

## 4. Restore the backup

Open Bocka and choose a password at once: until you do, anyone who can reach it can. Then open the settings, choose the file under **Restore**, enter your password and press **Restore**.

Check that your tasks are there.

**Did you keep all completed tasks in the old version?** Choose **Never remove** under **Settings → Keep completed tasks** again within 24 hours. After that, tasks you completed more than a month ago are removed.

## 5. Remove the old database

When everything has worked for a while, delete the old volume. This can't be undone.

```bash
podman volume rm bocka-pgdata      # or: docker volume rm bocka-pgdata
```
