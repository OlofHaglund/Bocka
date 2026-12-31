# Visual design

How Bocka looks, in the whole app. The owner asked for a complete overhaul and for normal, neutral colours; the rest is chosen by the team. The colours are the tokens at the top of `style/main.css`.

The app follows the owner's design language (`AGENTS.md` "Design"). This file has what that leaves open, and where Bocka deviates from it and why. No deviations so far.

- **Colours:** a white page, a light grey left pane and one accent, blue, for what can be pressed or is chosen. Red is only for overdue dates, errors and deleting. The dark theme has the same roles in dark greys. Text has a contrast of at least 4.5:1.
- **Lines, not boxes:** tasks are rows with a thin line between them, and subtasks the same, indented. Only what lies over the page has a box with a shadow: dialogs, menus, lists and the calendar.
- **Writing on a line:** the field for a new task and the title in the detail view are large text on a line. The line gets blue and thicker with the focus, instead of the outline that all other controls have.
- **The tick:** "bocka" means to tick off. The tick is a pen stroke that goes over the edge of its box, drawn when the box is ticked (at once with reduced motion). It is also next to the name on the login and setup pages. A setting that is on or off is a switch, without the tick.
- **Tags** are grey pills. The grips for dragging are faint until the pointer is on their row; on touch screens they are always clear.
- **Typeface:** Familjen Grotesk (SIL Open Font License, `public/fonts/OFL.txt`), from the app itself: the security policy allows no other source, and it is stored for use offline. Letters it doesn't have come from the system's font.
- The offline page has the font of the system: it loads nothing but its stylesheet.
- **Sizes:** controls are 2.75rem high (touch target), except small buttons in rows, chips and calendars. Corners are 6px, for dialogs and the login card 12px.
- On a wide window the pane stays in place, with its own scrolling, while the page scrolls.
