# Grimoire on Raspberry Pi

**Design proposal.** The [interactive example](raspberry-pi.html) uses sample data. For an
existing SSH familiar, see [Offload work to a Raspberry Pi](../README.md#offload-work-to-a-raspberry-pi).

Give a familiar its own computer. Ask Fern to research something on your phone, close the
laptop, then come back to a short answer with sources. The Pi runs the provider CLI, browser
and local tools. A hosted model still needs internet access and a provider account. No Mac or
Grimoire cloud account needs to stay online.

## First release: browser research

Start with a Pi 5 with 8 GB of RAM, [64-bit Raspberry Pi OS Lite](https://www.raspberrypi.com/software/operating-systems/)
and storage for the browser profile and workspace. This is a test target. Measure memory, heat
and response time on real hardware before publishing minimum requirements.

1. **Install once.** A signed ARM64 Debian package installs a Rust service managed by systemd.
   A setup command checks storage, time, Chromium and the chosen provider CLI. Sign in to
   [Codex](https://github.com/openai/codex/blob/main/codex-cli/bin/codex.js) or
   [Claude Code](https://code.claude.com/docs/en/setup) on the Pi. Provider credentials stay there.
2. **Pair a device.** The setup command displays the Pi's name and a short-lived QR code using
   the companion's pinned HTTPS pairing flow. Confirm the first owner locally. The owner can
   revoke a phone or allow another one to summon. Use Tailscale for remote access.
3. **Summon Fern.** Pick the Pi under **Runs on**. Show only providers the Pi reports as ready.
   Create a new workspace and isolated browser profile. Keep the existing Mac copy of any other
   familiar separate. Moving an existing familiar needs a deliberate export and import later.
4. **Give it a task.** In Chat, ask Fern to compare the official guides for two cameras. Show
   the current site, elapsed time, pages read, and **Stop**. The phone may disconnect. The Pi
   keeps working and saves the result, source titles, URLs and retrieval times beside the chat.
5. **Review the answer.** Each finding links to its supporting source. If a site blocks access,
   show what Fern could verify. Offer **Skip site** or **Stop**. Never ask for a password in chat.

### Boundaries

Start with public web research. Open one [headless Chromium](https://developer.chrome.com/docs/automation-and-testing/headless)
session on demand, close it when idle, and queue other browser tasks. Keep Chromium's sandbox
enabled. Use an ephemeral browsing session for public work. Keep the research account separate
from the service account that owns pairing secrets. Deny access to the host, local network and
private services from the browser, including redirects and subresources. Restrict network
access at the process boundary as well as checking URLs.

Treat pages as untrusted content. Research can navigate, search, read and save notes in the
task workspace. Do not expose a general shell, browser debugging port, account sign-ins,
uploads, purchases or form submissions with side effects. Limit the provider's own tools as
well as Grimoire's tools. Disable research mode if the selected provider cannot enforce those limits.
Stop closes the browser and cancels the provider turn. Keep partial citations. A restart marks
an unfinished task interrupted and offers **Resume** without replaying writes.

### Code to reuse

- Separate the host logic in [companion.rs](../src-tauri/src/companion.rs) from Tauri events.
  Reuse per-phone authorization, event polling, chat and the new summon contract. Back the
  secret store with Linux service credentials. Keep the SQLite database on the Pi.
- Add an optional device type and capabilities to the companion greeting and pairing response.
  Older hosts default to Mac. A Pi advertises research, available providers and whether desktop
  control is installed. The phone shows the right controls per device. Update Mac linking to
  recognize a Linux host before offering a Pi through a linked Mac.
- Reuse the browser session, numbered elements and pipe transport in
  [browser.rs](../src-tauri/src/browser.rs). Add Linux Chromium discovery, remove macOS-only
  flags on Linux and replace window events with host events. Send text progress by default.
  Stream a preview only while someone is watching.
- Use a stable request ID for each submitted task. A retry after a lost reply returns the
  existing task. Keep a bounded event log and reload chat after a gap.

## Second release: desktop control

Install an optional Linux desktop package. Start a private virtual display such as
[Xvfb](https://manpages.debian.org/trixie/xvfb/Xvfb.1.en.html) only for an approved session.
Give it a dedicated unprivileged user, an isolated desktop and an allowlist of apps. Keep
approval UI, credentials, the physical console and other familiars outside this session.

Implement the [Desktop interface](../src-tauri/src/computer.rs) for Linux. Translate key names
on the host, capture only the virtual display and expose the active app and last action to
the owner. Keep desktop control off by default. Allow one controller at a time.

| State | Event | Next state | Who can trigger it |
|---|---|---|---|
| Off | Enable for Fern | Ready | Owner |
| Ready | Request a named app and task | Waiting | Fern |
| Waiting | Allow this turn | Running | Owner |
| Waiting | Deny or time out | Ready | Owner or service |
| Running | Take over or lose the viewer | Paused | Owner or service |
| Paused | Hand back | Running | Owner with a live session |
| Running or paused | Stop, turn ends or idle timeout | Ready | Owner or service |
| Any | Revoke permission | Off | Owner |

Check control ownership before every input. Pause input while an approval is open. Stop and
revocation must interrupt queued input, close the virtual display and invalidate old frames.
The familiar cannot approve its own requests. A lost viewer pauses desktop control even though
public research can run unattended.

## Release checks

- Pair a phone directly, power down both Macs, and complete a research task with two verifiable
  sources. Disconnect the phone and reconnect before and after the task finishes.
- Run two tasks on one Pi. Confirm the second waits, cancellation frees memory and each
  familiar sees only its own files and cookies. Measure peak RAM and idle CPU after Chromium exits.
- Test a blocked site, a page requesting secrets, a revoked phone, a network outage, a full
  disk and a reboot. Keep previously saved results readable.
- For desktop control, verify that a denied request creates no display. Take over mid-click,
  disconnect and stop. Confirm no delayed input reaches any app and no session resumes on reboot.
