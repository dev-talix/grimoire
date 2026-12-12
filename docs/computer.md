# Computer control

A familiar on this Mac can see your screen, read an app's buttons and fields, open apps, click,
type, press keys and scroll. It's off for every familiar until you turn it on, and the familiar
asks you again before each session starts.

## Turn it on

1. Open **Tools > Computer**. Under **Familiars**, turn on the familiar you want to allow.
   Choose a Claude or Codex familiar running on this Mac.
2. Allow Grimoire under **Accessibility** and **Screen Recording**. **Open System Settings** goes
   straight to each pane. Grimoire only checks these permissions. It never asks macOS to change them.
3. Ask the familiar to do something on your Mac. The tools appear on its next turn.

The first time a familiar reads an app, macOS asks whether Grimoire may control System Events.
Allow it, or reading apps fails with a message that names the setting.

## A session

Review the approval card before you allow control. Each approval lasts for one turn at most. Any of these events ends the session.

- The familiar finishes its turn.
- You choose **Stop** in the panel or **Stop computer control** in the sidebar.
- The familiar hands the Mac back with `computer_release`.
- You turn the familiar off.
- 10 minutes pass without an action.

Only one familiar controls the Mac at a time. While a session is on, the panel shows what the
familiar sees and lists its latest actions. **Take over** pauses the familiar, so you can use the
Mac yourself. Its actions fail with "The person has taken over" until you choose **Hand back**.

## What a familiar can do

| Tool | What it does |
| --- | --- |
| `computer_screenshot` | Saves a JPEG of the main display and returns its path. One pixel is one screen point. |
| `computer_inspect` | Lists the windows and up to 150 controls of the app in front, or a named app, with points to click. |
| `computer_launch` | Opens an app by name with `open -a`. |
| `computer_click` | Clicks or double-clicks, left or right, at a point. |
| `computer_type` | Types up to 2,000 characters. A new line presses Return. |
| `computer_key` | Presses a key or shortcut, like `return`, `pagedown`, `f5` or `cmd+shift+t`. |
| `computer_scroll` | Scrolls up to 50 lines at a point. |
| `computer_release` | Ends the session. |

## Limits

Grimoire checks these before every action, right before anything reaches the Mac:

- The familiar has to call from its own main chat. Side conversations, check-ins and familiars
  on other Macs never get the tools.
- The switch is still on and the session is still the familiar's. Turning the familiar off or
  choosing Stop waits for an action already under way, then refuses the rest.
- Clicks and scrolls have to land on the main display and outside Grimoire's windows. Typing and
  keys are refused while Grimoire is the app in front. The familiar can't open or inspect Grimoire.
- No input goes out while any approval card waits for an answer, so a familiar can't click Allow
  on its own request or another one.

Screenshots go to `computer/<familiar>/screen.jpg` in Grimoire's data folder, readable only by
you. Grimoire deletes the file when the session ends. The panel keeps its live view in memory.

Only the main display works. A dev build started from a terminal gets the terminal's
Accessibility and Screen Recording permissions.

## How it works

`src-tauri/src/computer.rs` holds the switch, sessions, checks and tools. `computer/native.rs`
sends CoreGraphics mouse and keyboard events, takes screenshots with `screencapture` and `sips`,
and reads apps through System Events with JavaScript for Automation. The switch lives in the
`computer_access` table, which `computer::init` creates when it's missing.
