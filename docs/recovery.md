# Recovery after a restart

Mission Control on Home's Today view lists what each familiar is doing now and what stopped short. You
can see the list again after Grimoire quits, crashes or your Mac restarts. Grimoire never runs a stopped
job again on its own. You decide what happens next.

## What it lists

- **Working**: a turn running in a familiar's chat. Stop ends it and cancels that familiar's queued messages, the same as the chat's stop button.
- **Queued**: a message waiting for the familiar's current turn to finish.
- **Paused**: a turn that couldn't run. A plan limit paused it, or Grimoire closed before it started.
- **Cut off**: a turn that was running when Grimoire closed. The row says how many tool steps it took
  first, so you can check what already happened before you retry.
- **Spell casts**: casts running now, and casts Grimoire stopped when it last closed. Open Spells to
  resume one. A resumed cast skips the steps it already finished.

Each turn row comes from the chat message it was queued for. Turns that finish, fail or that you stop
leave the list, since the chat already shows how they ended.

## At launch

Before any ritual, check-in or message can start a turn, Grimoire settles what the last launch left open:

| Before the quit | After the launch | In the chat |
| --- | --- | --- |
| Running | Cut off | The partial reply shows "Cut off when Grimoire closed" |
| Queued | Paused, "Grimoire closed before it started." | The message shows Paused, with Edit and retry for your own text |
| Spell cast running | Stopped | The cast resumes from Spells |

Results from helpers and from other familiars that were queued wait for the familiar's next turn, as
they do when a limit pauses them. Your own messages, rituals and spell steps never resend themselves.

## What you can do

- **Retry** puts your message back in that chat's composer. Nothing sends until you press send. Retry
  only appears for messages you typed without attachments. Ritual and spell turns run again from their
  own pages.
- **Open** goes to the chat and the message.
- **Clear** removes a paused or cut-off row. **Clear stopped** removes all of them. Clearing changes
  nothing in the chat.

## Limits

- Mission Control covers turns in familiars' main chats and spell casts on this Mac. Helpers, check-ins
  and rooms keep their own "interrupted" markers in their own lists. Familiars on a linked Mac show their
  jobs in Mission Control on that Mac.
- A spell cast stopped by a quit shows until the next launch. Its history stays on the Spells page.
- The list lives in the `turn_jobs` table, which Grimoire creates if it's missing. An older Grimoire
  opening the same database ignores it.
