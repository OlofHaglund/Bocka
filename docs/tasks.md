---
title: Tasks
nav_order: 3
---

# Tasks

## Quick Add

From the simple task addition bar at the top you can add new tasks. Tags can be added to tasks from the addition bar with `#`. Existing tags are provided to select from. If none is selected a new tag will be created. The `#` is only for typing: tags are shown without it.

## Due Date, Start Date, Reminders and Recurrence

You can set due date, start date, reminders and recurrences by clicking the calender icon that is inside the addition bar.

### Repeating tasks

Choose how often the task repeats under **Repeat**. It needs a due date. When you check the task it moves to its next date.

- **Forever** keeps it going until you turn off the repeat or delete the task.
- **Until** lets you pick the last day. When there is no date left up to and including that day, checking the task completes it for good.

Tasks made from a template repeat forever; open the task to set a last day.

## Delaying a task

Right-click a task to postpone it. On a phone or tablet, press and hold its title instead. With the keyboard, use the Menu key or Shift+F10 on the title.

- **Delay to tomorrow** moves the due date to tomorrow. It is not shown if the task is already due tomorrow or later.
- **Delay to…** opens a calendar. Click a day to move the task there. Only days later than today and the current due date can be chosen.

A start date moves by the same number of days, and a reminder comes on the new day instead. For a repeating task only this occurrence moves; after you check it, it continues on its usual schedule. Subtasks keep their own dates.

A message shows the new date, with an **Open task** button in case you want to change something.

## Description

Description for the task can be set after the task has been created by clicking on the task title in the task view. The description supports markdown according to the commmonmark specification.

## Changing the order

New tasks come at the top of the list. To change the order, drag a task by its grip (the six dots at its left edge) to the upper or lower edge of another task. A line shows where it goes. On a phone or tablet, press and hold the grip for half a second until the drag starts.

If you drop it on the middle of a task instead, it becomes a [subtask](#subtasks) of that task.

Without dragging: open the task's menu (right-click, a long press on its title, or the Menu key or Shift+F10 on its title) and choose **Move up** or **Move down**.

A task has the same place in all views. Subtasks can change places under their task, and the tasks of an event within their phase.

## Subtasks

Open a task by clicking its title and type in the **Add subtask** field to add a subtask; press Enter to add it and keep typing the next one. You can also right-click a task in the list (press and hold its title on a phone) and choose **Create subtask**. Tags can be added with `#` as in the addition bar. A subtask opens in the same dialog, with a button back to its parent. Subtasks have no recurrence.

In the lists a task shows how many of its subtasks are done (for example 2/5), and its open subtasks are listed indented under it. A subtask that belongs in a view without its parent is shown on its own with "in:" and the parent's title.

When you check a task with open subtasks you are asked "Are all subtasks done?": **Yes, complete all** completes the task and its subtasks, **No** leaves everything as it was. Checking a repeating task this way moves it to its next date and makes its subtasks open again. Deleting a task deletes its subtasks too; Undo brings them all back.

### Making a task a subtask by dragging

Every open task has a grip (six dots) at its left edge. Drag a task by its grip and drop it on the middle of another task to make it a subtask of that task; the tasks you can drop it on are highlighted while you drag. On a phone or tablet, press and hold the grip for half a second until the drag starts, then move your finger to the other task and lift it. Dragging a subtask onto another task moves it there. To make a subtask a task of its own again, drag it onto **Drop here to make it a task of its own**, which appears at the top of the list while you drag a subtask.

After every move a message says where the task went, with an **Undo** button that puts it back.

A task that has subtasks of its own, or that repeats, cannot become a subtask, and a task can have at most 50 subtasks.

Without a mouse: open the task's menu (right-click, a long press on its title, or the Menu key or Shift+F10 on its title) and choose **Make subtask of…**. Type in the filter field to find the task, then choose it. On a subtask, **Make independent** makes it a task of its own.

## Actions

A task can do things by itself when you check it, such as creating new tasks. For example, checking "Hang up the laundry" can create "Put the clothes away" for tomorrow.

Open the task by clicking its title and press **Add action** under **When checked**. Then choose what it does:

- **Create a new task** adds a task with the title you type.
- **Change the title** gives this task a new title. If the task repeats, the old title comes back for the next time. If you type a title yourself, yours stays.
- **Notify my devices** sends a notification with the task's title to every device where notifications are on.

For a new task you also choose how many days after you check the task it is due. Leave the days empty for no due date, or use 0 for the same day. Tags can be added with `#`. Use the arrows to change the order and × to remove an action. A task can have up to 10 actions, and they are saved as you go.

The new task also gets the tags of the task you checked. A repeating task creates the new tasks every time you check it.

If you uncheck the task, the tasks it created are removed again, unless you have changed or checked them, and a changed title goes back. For a repeating task this works on the same day.

If there is no room for the new tasks, for example because you have 500 open tasks, the task isn't checked and you see why.

## Timer

Every task can have a timer, for example for a washing machine. Open the task, fill in hours and minutes under **Timer** and press **Start** or Enter. A timer can run for up to 24 hours. The time left is shown in the task and in the lists. **Stop** ends the timer without running any actions.

Under **When the time is up** you can add actions, in the same way as under **When checked**. The days count from the day the time is up.

For example, when the timer of "Start the washing machine" ends, the title can change to "Hang up the laundry" and your phone can tell you so.

When the time is up, the actions run and a message at the top of the page says so. This also works when you don't have Bocka open: the server keeps the time. If the server was off, the actions run when it starts again. If there is no room for the new tasks, none of them are created and the message says why. You still get the notification.

Checking a task stops its timer. The length is remembered for the next time you start it.
