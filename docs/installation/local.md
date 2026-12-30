---
title: Without a password or stored data
parent: Installation
nav_order: 5
---

# Without a password or stored data

Bocka can also keep your tasks in your browser instead of on the server. The server then only delivers the app. There is no password and nothing to set up, and everyone who opens it has their own tasks in their own browser.

Choose this if you use Bocka in one browser only, or want to try it.

## What is different

- **Your tasks are only in that browser.** They are not sent to the server, and other devices and browsers don't see them.
- **Without a connection** Bocka still opens and works, once you have opened it before.
- **Timers** and their actions run while Bocka is open. If the time is up while it is closed, they run the next time you open it.
- **Reminders** are shown in Bocka while it is open. There are no notifications.
- **Anyone who can use your browser can read your tasks.** Don't use it on a shared computer.

## Don't lose your tasks

If you clear the browser's data for the site, your tasks are gone. In a private window they are gone when you close it.

- **Download a backup regularly.** Bocka shows how old your last backup is and reminds you every 30 days.
- Under **Settings → Where your tasks are**, press **Ask the browser to keep them**. The browser then doesn't delete them on its own when the disk is full. Not every browser agrees.

## Start it

Set `LOCAL_ONLY=true`. No volume is needed.

```bash
podman run -d --name bocka --restart unless-stopped \
  -p 127.0.0.1:3000:3000 -e LOCAL_ONLY=true \
  --user 10001:10001 --read-only --cap-drop ALL \
  --security-opt no-new-privileges \
  docker.io/j0ffe/bocka:main
```

With Docker, write `docker` instead of `podman`. Open http://localhost:3000 and start using it. On another address than `localhost` it needs HTTPS.

## Move your tasks

A backup from a Bocka with a server can be restored in one without, and the other way around. Download it under **Settings → Backup**, and choose it under **Settings → Restore** in the other.

If you turn on `LOCAL_ONLY` for a Bocka that already has tasks on the server, it does not start, because those tasks would no longer be shown. Its log says what to do.

If you change a Bocka without stored data to one with, at the same address, your browser still has its tasks. Bocka then asks what to do with them. Press **Download backup**, then **Use the server's data**, and restore the backup in the settings.
