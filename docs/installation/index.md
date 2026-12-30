---
title: Installation
nav_order: 2
---

# Installation

The recommended way is to set it up with Docker or Podman.

The ready-made images are for ordinary PCs and servers (amd64). On ARM, such as a Raspberry Pi, you have to [build](build.md) the image yourself.

The application is small enough to be hosted on free-tier solutions in the cloud. Verified on the following cloud services:
- [Google Cloud](https://docs.cloud.google.com/free/docs/free-cloud-features#compute)

Other services have not been tested but should work.

Do you only want to use Bocka in one browser? Then it can run [without a password or stored data](local.md) on the server.

## On your own computer

Without HTTPS, Bocka only works on the computer it runs on, at `http://localhost:3000`, and not in every browser. Firefox and Chrome work. Browsers built on WebKit, such as Safari and GNOME Web, don't keep you logged in there: use another browser, or set up HTTPS.

## On the internet

Bocka must be reached over HTTPS, through a reverse proxy that you set up yourself. Finish the first setup before you make it public: the first person to open a new Bocka chooses the password.

Bocka limits failed logins by itself. If your reverse proxy can also limit the number of requests per visitor, turning that on gives extra protection, but it is not required.

## Good to know

- **Short breaks:** While you restart or upgrade it, open devices go on working and send their changes afterwards. Reload Bocka on them after an upgrade.
- **Notifications** are sent through the service of your browser: Google, Mozilla, Apple or Microsoft. The content is encrypted, but they can see your server's address and when a notification is sent, and how big it is. Your server must be able to reach them over HTTPS. Browsers that use another service can't get notifications.
- **No shell:** the container has no shell, so you can't log in to it to look around. Use the container's logs. You can still run Bocka's own commands, such as `bocka reset-password`.

## Backups

Bocka does not make backups by itself. Backing up your data is your own responsibility: everything is stored in one file, and if that disk fails without a backup, your tasks are gone. How to make and restore a backup is described in [Settings](../settings.md#backup-and-restore).
