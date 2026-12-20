Placeholder text: "+ Create new task"

| Placeholder text <-----> date-picker |


L <-----> R Indicates space between.
L is justified left.
R is justifed right.

No add task button, will be recored with an enter. The date-picker should be placed so it looks like it was place inside the input field.

When cliking outside of the date-picker it should be closed

Details (team, AS-64): a pointer press outside the date popover and outside its
calendar button closes the popover; Escape closes it too and puts the focus back
on the calendar button. Closing keeps everything chosen so far (dates, repeat,
reminder); nothing is submitted. A month calendar opened from a date field inside
the popover closes the same way (a press outside that calendar), and a press
inside the open calendar never closes the popover.
Escape closes an open month calendar first and nothing else, wherever the focus
is, and puts the focus on the date button; the next Escape closes the popover or
dialog around it. A click on the field's label closes an open calendar too.
When the list is loaded again, the popover and an open month calendar stay open.
They close after a task is created and when the view changes.
Only the calendar of a repeat's "Until" closes; its date is kept.

## Calendar View

This is the view that is shown when clicking the Calendar Icon.

If multiple days can be selected for an repeat option then create a row starting on monday. Cliking on them toogles them. Toggled on means tday i selected.

M T W T F S S

## Mobile

The taks creation view is hiddin but can be brought up by pressing the "+" Circle at buttom right corner.

Details (team, AS-64):
- Mobile means a viewport width of at most 700px (owner decision); the same
  breakpoint as the hamburger menu ([Home-Screen.md](Home-Screen.md)).
- The "+" is a round button (at least 3.5rem, `aria-label="Create new task"`,
  `aria-expanded`) fixed to the bottom right corner, above the undo toast.
- Pressing it shows the create form at the top of the right pane and puts the
  focus in the title field; the "+" turns into "×" (`aria-label="Close"`) that
  hides the form again. Escape also hides it. After a task is created the form
  stays open for the next one.
- The form is hidden with CSS only, so without JavaScript (before hydration) it
  is shown as on a wide screen, and nothing changes above 700px.
