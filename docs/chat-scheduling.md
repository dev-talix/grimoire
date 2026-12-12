# Schedule work in chat

In a new chat with a local Codex or Claude familiar, try "Every Friday at 4 PM, review my open tasks and flag blockers." Review the schedule and the full prompt in the approval card before choosing **Allow once**. That approves saving the recurring ritual. Future runs use the familiar's existing access, approval rules and budgets. Open **Rituals** to see or edit the result.

Ask the same familiar to change the time, pause the ritual or resume it. If someone edits or deletes the ritual during approval, ask again. The familiar can manage its own timed rituals. Use the editor for spells and event triggers.

For a local alert, try "Remind me in an hour to review the report." One-time reminders do not start a model turn. They appear in **Rituals** and follow the **Rituals and spells** notification setting. If the app is closed, an overdue reminder appears at the next launch. Cancel a pending reminder there or ask the same familiar to cancel it. Dismiss a delivered reminder to clear it. Deleting the familiar also removes its reminders. Reminders stay on this Mac and are excluded from exports.

## Tool behavior

* `list_schedule` returns the familiar's timed rituals, reminders and the Mac's current time. Timestamps on stored rows are Unix milliseconds.
* `schedule_ritual` accepts a name, a prompt and a daily or interval schedule. Pass an existing ID and only the fields to change for an edit. A daily time follows the Mac's local clock. Monday is 1 and Sunday is 7.
* `set_reminder` takes a message and either an RFC 3339 timestamp with a UTC offset or a positive number of minutes in `inMinutes`. To cancel, supply only `cancelId`.

Each change asks for a separate decision. Denial or a two-minute timeout leaves the schedule unchanged. Approving after the reminder time has passed also leaves it unchanged.
