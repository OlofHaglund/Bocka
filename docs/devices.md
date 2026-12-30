---
title: Several devices and offline
nav_order: 5.5
---

# Several devices and offline

You can use Bocka on as many devices as you like: open it in the browser on each one and log in with your password. (If you run Bocka [without stored data](installation/local.md), every browser has its own tasks instead, and this page doesn't apply.)

Your tasks are on your server, and every device where you are logged in has a copy. What you change on one device shows up on the others within about half a minute, or as soon as you go back to Bocka there.

## Without a connection

Once you have opened Bocka on a device, it also opens and works there without a connection, or while your server is down. You can do almost everything. The changes wait on the device and are sent when it reaches the server again. You don't have to do anything for that, but Bocka must be open.

If the server can't be reached, a line at the top says how many changes wait. Under **Settings → Where your tasks are** you see the same, and when the device last synced.

What needs a connection:

- **Timers** end on the server. Without a connection a timer stops at 0:00, and its actions run once the device has a connection again. If the server was told about the timer, it ends on time there.
- **Notifications** come from the server.
- **Restore**, **Change password** and **Log out**.
- This guide.

## When you change the same thing on two devices

- Different things about a task are both kept: rename it on one device and move its date on the other, and you get both.
- If it is the same thing, such as the title, the latest change counts.
- If you delete a task, it stays deleted, even if you changed it on another device.
- If you check a repeating task on both devices for the same day, it counts once.
- If you create the same tag on both, you get one tag.
- If you create two views or events with the same name, one of them gets a number after its name.

Sometimes a change can't be kept, for example because the task was deleted meanwhile. A message on the device where you made it then says so.

Keep the clock of your devices on automatic. Bocka corrects a clock that is wrong, but not one that you change back and forth.

## If you see a message at the top

- **Log in again to sync this device:** you have been logged out because the device was not used for a long time. Your changes are still there and are sent after you log in.
- **The server has another version of Bocka:** you have updated the server. Press **Reload**.
- **The server has other data than this device:** your server was set up anew, or this browser has tasks from before it had a server. Bocka does not delete anything until you choose. Press **Download backup** if you want to keep the tasks on the device, and then **Use the server's data**. You can restore the backup in the settings afterwards.

## Shared, lost and sold devices

The tasks on a device can be read by anyone who can use your account on it, also without a connection.

- **Log out** on a device you no longer use, or that belongs to someone else. That deletes your tasks from it.
- **Lost a device?** Choose **Log out on all other devices** in the settings of another one, or change your password. The lost device deletes its copy the next time it opens Bocka with a connection. Until then the copy is still on it, so a screen lock is important.
