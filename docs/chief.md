# Chief of staff

The person picks one familiar as chief of staff. The chief takes a goal, checks who can help, hands pieces to the familiars the person allowed, checks each result, and gives one consolidated reply.

## Autonomy

The person sets three things in Tools > Chief of staff, including the autonomy level, the familiars the chief can use, and the most handoffs per goal (1 to 12). The backend enforces all three.

| Level | What the chief can do |
| --- | --- |
| Plan only | See who's available and propose a plan. `chief_delegate` is hidden and refused, and so are `ask_familiar` and `message_familiar`. |
| Ask me first | Hand work to allowed familiars with `chief_delegate`. The person approves each handoff. Ordinary `ask_familiar` and `message_familiar` are refused, so the approval can't be skipped. |
| Within limits | Hand work to allowed familiars without asking, up to the cap per goal. The chief must use `chief_delegate` so every handoff counts. |

These rules sit on top of what was there before:

- Handoffs go through `delegation::run`, so the "Who can ask whom" setting, its approval prompt, loop and chain limits, and the 10-minute wait still apply. When "Approve each question" is on, the chief doesn't add a second prompt in Ask me first.
- Each worker answers in a side conversation with its own access, permissions, and approvals. The chief never changes anyone's access and grants no shell access.
- The chief must run on this Mac with Claude or Codex, since it needs Grimoire's tools. Workers can be any familiar saved on this Mac, including SSH familiars. Familiars on linked Macs can't be chief or workers.

## Grants

Every save that changes the settings issues a new grant id. Each goal records the grant it started under. Every chief action on a goal checks that grant against the current one, so a goal started under older settings stops ("Settings changed") instead of carrying on. Turning the chief off, deleting the chief, or settings Grimoire can't read also stop the chief from acting. Unreadable settings refuse ordinary delegation for every familiar, since the chief can't be told apart.

## Flow

1. A goal starts in one of three ways: from the page (`chief_start`), from the chief's own chat (`chief_start_goal`), or from another familiar's main chat (`route_to_chief`, at most 5 per 10 minutes). Goals from the page or another familiar arrive in the chief's main chat as a message labeled "Chief of staff: ...".
2. The chief calls `chief_roster`: the allowed familiars, their skills, and their workload (busy in main chat, running helpers, open handoffs, open chief tasks).
3. It hands out tasks with `chief_delegate` and notes progress with `chief_progress`. The page updates on the `chief_changed` event.
4. It records a pass or fail for every result with `chief_verify`. A reply that comes back after 10 minutes arrives as a new message, and the chief passes it as `result`.
5. `chief_finish` refuses while a task is still out or a result is unchecked. Its reply shows on the page. For a routed goal, the reply also goes back to the familiar that routed it.

Chief tools work only in main chats. Helpers, check-ins, and side conversations can't use them. When Grimoire quits mid-handoff, the next launch marks those tasks interrupted.
