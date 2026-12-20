The standard view of the application should be a left pane and a right pane. With the Right Pane being the task list.

No header

+--------------+----------------------------+
| Left Pane    | Right Pane                 |
|              |                            |
|              |                            |
|              |                            |
|              |                            |
|              |                            |
|              |                            |
|              |                            |
| Icon Setting |                            |
+--------------+----------------------------+ 

## Details

Added by the team.

- The left pane is [Left-Pane.md](Left-Pane.md), filling the window height, with the settings icon pinned to its bottom.
- The settings icon links to the settings page ([settings.md](settings.md)).
- Change password and log out are on the settings page.
- The right pane holds, from top to bottom: the notice banner ("Password changed."), the error banner, the create form, the active tasks and the completed-today area.

## Mobile

On mobile the Left Pane will be hidden behind a hamburger menu that will open a selection menu filling the screen.

Details (team):
- Mobile means a viewport width of at most 700px (owner decision). Above it the
  layout is unchanged. This replaces the earlier stacking of the panes.
- A hamburger button (☰, `aria-label="Menu"`, `aria-expanded`,
  `aria-controls`) sits at the top left of the right pane, on the same line as
  the view's heading.
- Pressing it shows the left pane as a full-screen menu (same content: views,
  events, tags, the create buttons and the links at the bottom) with a
  close button (×, `aria-label="Close menu"`) at the top right. Escape closes it
  and returns the focus to the hamburger button. While it is open the page
  behind does not scroll.
- Choosing a view or tag (a link) closes the menu by loading the page; the
  "Create new View/Event" dialogs open over the menu.
- Without JavaScript the hamburger is a link to `#left-pane` and the pane is
  shown below the list instead (no-script fallback).

## Details

- There is no heading for the view. The app's name is only in the page title, and the hamburger has a bar of its own (`.pane-bar`), also on the settings page.
- Opening the menu moves the focus to its close button, closing gives it back. Any link in the menu closes it.
