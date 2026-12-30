# Move Tasks

## User Story

As a user I want to be able to move tasks between different phases by dragging or right clicking on them.

### Decisions
Owner (2026-12-22): drag between the Before / On the start day / During / After sections of an event view, or choose the phase from the context menu. Design in [events.md](../design/events.md) "Moving between phases (EV007)"; the details there were chosen by the team.

## Abuse Cases

Rating: Impact / Likelihood (L/M/H). Ordered by risk.

### EV007-A1 A drop does something else than intended
- **Actor:** The owner (mistake on a touch screen); a bug.
- **Target asset:** The owner's tasks.
- **Goal:** (Accidental) dropping on a section makes the task a subtask, or dropping on a task changes its phase, or the phase of another event changes.
- **Abuse path:** 1) Drag a task over rows and sections of an event view and let go between them. 2) Or drag in a task that is part of two events.
- **Impact:** M. **Likelihood:** M.

### EV007-A2 Changing phases cross-site or of other tasks
- **Actor:** Malicious website; script with a session.
- **Target asset:** The owner's tasks.
- **Goal:** Set the phase of tasks without the owner, or of a task that is not part of the event.
- **Abuse path:** 1) A cross-site POST to `set_task_event_phase`. 2) A call with a task outside the event, a malformed handle or an unknown phase.
- **Impact:** L. **Likelihood:** L.

### EV007-A3 No way without a mouse
- **Actor:** The owner with a keyboard or a screen reader.
- **Target asset:** Using the app.
- **Goal:** (Accidental) the phase can only be changed by dragging.
- **Abuse path:** 1) Try to move a task between phases without a pointer.
- **Impact:** M. **Likelihood:** M.

## Mitigations

| Abuse case | Preventive | Detective |
|---|---|---|
| A1 | A section accepts a drop only outside the task rows, and only when it is another phase; a row accepts only the subtask drop of TK010. The phase is set for the event of the view only. Every move shows "Moved to <phase>." with Undo. | Browser test of drops on rows, sections and between them; HTTP test that other events keep their phase. |
| A2 | The existing `set_task_event_phase` with its Origin guard, session and checks (`task_gone`, `event_gone`, `event_not_member`, `event_phase`). | Its existing tests, and a test of the call the drop makes. |
| A3 | The context menu of a task in an event view gets "Move to Before / On the start day / During / After"; the detail dialog's "Phase in <event>" stays. | Browser test with the keyboard. |

### Validation checks (tests)
- Dragging a task by its grip onto another section of an event view sets its phase for that event; it is shown in the new section after the drop and after a reload; its due date doesn't change and the marker shows if it doesn't fit.
- While dragging, the other sections are highlighted as drop targets; its own section is not. Dropping on a task row still makes it a subtask (TK010); dropping outside a section changes nothing.
- Subtasks stay with their parent; dragging a subtask onto a section changes nothing.
- The banner "Moved to During." has Undo, which puts the task back in its phase.
- The phases of the task in other events don't change.
- The context menu in an event view has "Move to …" for the three other phases, and works with the keyboard; outside event views it isn't shown.
- Touch: a long press on the grip and a drop on a section move the task.
