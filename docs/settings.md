---
title: Settings
nav_order: 6
---

# Settings

Open the settings with the gear icon at the bottom of the left pane.

## Backup and restore

Bocka does not make backups by itself, so download one regularly and keep it on another device.

- **Download backup** saves a file with all your tasks, tags, views, events and templates. Anyone who gets the file can read everything in it, so store it somewhere safe. Your password is not in the file. The backup also has changes that this device has not sent to the server yet.
- **Restore** replaces everything in Bocka with what is in the file. Choose the file, enter your current password and press **Restore**. All your devices get the restored tasks. Changes that another device made before that and has not sent yet are lost. This cannot be undone, so download a fresh backup first if you are unsure. Restore into the same version of Bocka as the backup came from, or a newer one: an older version may refuse the file, for example if it has sub tags.

## Where your tasks are

Here you see when this device last synced with the server and how many changes wait to be sent. More about that in [Several devices and offline](devices.md).

## Notifications

Notifications show the title of the task, also on a locked screen. If others can see your screen, turn off notifications on that device, or hide their content in the settings of the phone or computer.

## Completed tasks

Under **Completed tasks** you see the tasks you checked during the last month. Open **Completed in the last month** to see the list. **Uncheck** makes a task open again and **Delete** deletes it, with **Undo** right after.

Completed tasks are removed for good one month after you check them. A task with subtasks stays until all its subtasks are done and a month has passed. If you want to keep everything, choose **Never remove** under **Keep completed tasks**; the list then shows all completed tasks. When you switch back to **One month**, the first removal waits 24 hours, so you have time to download a backup. It also waits 24 hours after you restore a backup: the backup does not contain this choice, so check it then.

## Logging out

A device stays logged in until it has not been used for 90 days, and at most for a year.

- **Log out** logs out the device you are using and deletes your tasks from it; they stay on the server. If there are changes that can't be sent right now, Bocka asks first. It also stops the device's notifications, which come back when you log in again if they were on.
- **Log out on all other devices** is for a lost or sold device. Every device except the one you are using has to log in again, and they stop getting notifications. They delete their copy of your tasks the next time they reach the server. Changes they have not sent yet are lost.

If someone else may know your password, change it instead under **Change password**. That also logs out all other devices.

## Which version you have

The version of Bocka that is running is at the bottom of the settings, under **About**. Compare it with the [newest release](https://github.com/OlofHaglund/Bocka/releases) to see if there is an update, and mention it when you report a problem.

**Documentation for this version** next to it opens this guide on your own server, at `/doc`. So does the book icon at the bottom of the left pane. It always describes the version you run and works without the internet. The guide on [bocka.olofhaglund.name](https://bocka.olofhaglund.name/) describes the newest version.
