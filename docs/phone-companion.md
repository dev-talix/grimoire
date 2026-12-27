# Phone companion

Talk to your familiars from an iPhone or Android phone. Your Mac runs each turn with the same
provider, model, tools and permissions you chose on the desktop. You can also use the browser
companion for text chat, attachments, decisions, drafts and Today.

## Personal beta

Use the Mac app from the same build as the phone. The version number alone cannot tell you
which phone features a Mac supports. On an older Mac that already supports pairing, you can
still chat and answer questions. The phone hides controls the Mac cannot use.

1. Quit Grimoire, including its menu bar helper. Copy `~/Library/Application Support/dev.talix.grimoire`
   to a private backup before you open the beta. It uses the same data folder and may upgrade it.
   Keep the old app and open the unzipped Mac beta separately. Run just one copy at a time.
2. On iPhone, install the internal build in TestFlight on iOS 17 or later. For a development IPA, use a device included in the development profile. Connect it to
   the Mac. In Xcode, open **Window > Devices and Simulators**, select the phone and add the IPA
   under **Installed Apps**. Development builds require Developer Mode on the iPhone.
3. On Android 8 or later, transfer and open the signed APK. Dictation needs Android 12 or later
   and an on-device language model. When changing signing keys, unpair before removing a previous
   build. Install the new one and pair again.

The personal builds use in-app alerts only. Keep the packages private, especially the IPA,
which includes the device provisioning profile.

## Connect a phone

1. On your Mac, open **Settings > Phone**. Turn on **Local network** for direct connections at home.
   Keep the Mac awake and Grimoire running. The Background switches are optional.
2. For access away from home, sign both devices into the same Tailscale network. Have Tailscale
   running on the Mac when you show the QR code so the phone learns both routes.
3. Choose **Show a pairing code**. In Grimoire on your phone, tap **Scan QR code** and scan
   the Mac screen. Allow local network access if prompted. Name the phone and tap **Pair**.
   The scanner verifies the Mac using the certificate fingerprint in the QR code.
   To skip the scanner, choose **Copy pairing link** on the Mac and open the link on the phone,
   from Messages, Notes or AirDrop. The phone connects without a code to type or a
   button to tap. If it can't connect, the form stays filled in so you can try again.
   Each link works once. Opening it again on that phone says it was already used.
4. With both routes paired, leave **Automatic** selected. The phone checks the local network
   first and tries Tailscale if the Mac is unreachable. Open phone settings to see which route
   connected, or select **Local network only** or **Tailscale only**.
5. On the Mac, **Share brief** allows one phone to read Today. **Linked chat** allows that phone
   to read and send text to agents on linked Macs. Both are off by default. Linked Macs must
   still be connected to the paired Mac over Tailscale. Files, Stop and approvals for a linked
   agent stay on its home Mac.

## Pair without opening the Mac

An agent outside Grimoire, such as Claude Code, can make a pairing link for you while the Mac's
screen is locked. Grimoire has to be running there.

1. On the Mac, open **Settings > Phone** and turn on **Agent access**. It's off by default. If you
   can't get to the window, turn it on from a terminal, which asks for that Mac's login password:

   ```sh
   ssh -t studio /Applications/Grimoire.app/Contents/MacOS/grimoire mcp on
   ```

   Leave out `ssh -t studio` on the Mac itself. `grimoire mcp off` turns it off and takes no password.
2. Add Grimoire's MCP server to your agent. For Claude Code on the same Mac:

   ```sh
   claude mcp add --scope user grimoire-phone -- /Applications/Grimoire.app/Contents/MacOS/grimoire mcp
   ```

   For a Mac you reach over SSH, run it there instead:

   ```sh
   claude mcp add --scope user grimoire-phone-studio -- ssh studio /Applications/Grimoire.app/Contents/MacOS/grimoire mcp
   ```

3. Ask the agent for a pairing link and open it on your phone. The link is a page on your Mac, so the
   phone needs Tailscale. Tap **Open Grimoire** to pair. On a computer the same page shows the QR code.
   Without a Tailscale address, you get a link that opens the app over the local network.

| Tool | What it does |
|---|---|
| `phone_status` | Lists paired phones, when each was last seen and this Mac's addresses |
| `make_pairing_link` | Makes a one-time link and replaces any earlier code |
| `remove_phone` | Unpairs a phone by name or id |

A paired phone can approve what familiars ask for, so Grimoire turns familiars away. It refuses any
process it started and any process in a macOS sandbox, which covers a workspace-only Codex familiar's
commands. It can't stop everything. A familiar whose commands run outside a sandbox could hide where
they came from. That includes one with full access, one whose command you approved or always allow,
and one another Mac runs here over SSH. Commands like that can already change Grimoire's own files.
If you don't trust such a familiar, leave the switch off.

The link stays in your agent's chat history, where it's useless once used or expired.

## Use more than one Mac

In the iPhone or Android app, open **Settings > Pair another Mac**. Use a fresh code from the
second Mac. Each Mac has its own credentials and connection preference. Removing or forgetting
one Mac leaves the others paired. In a browser each Mac still has its own page.

**Chat** lists the familiars on all paired Macs. If a familiar also appears through a linked Mac,
the phone prefers the online direct connection when it can identify both copies. Opening a chat
selects that connection for **Today**, **Inbox** and **Drafts**. To switch without opening a
chat, choose **Settings > Active Mac**. Linked chats still support text only.

## Summon a familiar

1. On the Mac, open **Settings > Phone**. Turn on **Summon** for the phone. This is off by
   default. Turn on **Linked chat** as well to allow creation on Macs linked to this one.
2. On the phone, open **Chat > + Summon**. Enter a name, choose a Mac and select Codex or Claude.
   The provider must be installed and signed in on that computer to answer messages.
3. Tap **Summon familiar** to open the new chat. The Mac uses the provider's default model and
   creates a new folder with workspace access. Edit the familiar on its home Mac for other
   settings. Set up SSH hosts, including Raspberry Pis, in the desktop app.

If a connection drops while you summon, check the list before retrying. The Mac may have
already created the familiar. A Mac running an older build won't offer Summon.

## Pairing and connection tips

Manual pairing uses the Tailscale address and eight-character code. Browser pairing also uses
Tailscale. Older phones keep their existing pairing. To add a missing route, unpair and scan a
fresh QR code with both networks available. Each code expires after ten minutes, five wrong
guesses or one successful pairing. Grimoire limits pairing to 20 attempts a minute. A pairing
link carries the same code, so it has the same limits. Send it only to your own devices, and
only open a pairing link that came from your own Mac.

If local access fails, check that both devices use the same private IPv4 subnet. Guest Wi-Fi may
isolate clients. Allow Grimoire in Local Network privacy settings and check the Mac firewall.
A different device at an old address cannot pass the certificate check. A network error during
a send can leave the outcome uncertain. Check the chat before sending again.

## What you can do

- **Chat** shows recent conversations across your paired Macs. A phone follows each
  familiar’s active chat. Switch threads on the Mac. Tap **Stop**, then **Stop turn** to interrupt
  the reply and cancel queued messages. A stopped action may already have made changes.
- **Model**: tap the model under a familiar's name to pick another model its provider lists.
  The next message uses it, as on the Mac. The effort setting stays if the new model offers it.
  Change the effort, provider, access or an ACP agent on the Mac. Familiars on a linked Mac and
  Macs with an older Grimoire show the model without the picker.
- **Files** are available for Claude and Codex running on this Mac. Attach one file up to 4 MiB.
  For larger supported photos up to 32 MiB, the phone tries to make a smaller JPEG and labels it
  before you send. The original stays on your phone. The Mac stores the attachment with the chat.
- **Dictate** puts the transcript into the composer for review. Dictation stops after a minute.
- The phone button starts a **voice call** with the familiar. A bar over the chat shows whose turn
  it is. Each thing you say is sent after a short pause, and sentences are read aloud as they
  arrive, then the phone listens again. Tap the line in the bar to send right away or to interrupt.
  You can mute the microphone, and scroll or type in the chat during the call.
- What you and the familiar say on a call stays out of the chat. The familiar still remembers it,
  and posts an outcome such as a list, a link or a decision as a normal message. If you hang up
  before a reply is read, your question and the reply show up in the chat. The Mac still shows the
  tools the familiar uses. With an older Mac app, or a familiar on a linked Mac, everything said on
  the call shows in the chat.
- On iPhone, the gear in the call bar picks the **microphone**, such as the iPhone’s own, AirPods or
  a USB one, and the familiar’s **voice**. Dictation uses the same microphone. The list has the
  voices installed on the phone. You can download more under **Accessibility** in its Settings.
- Transcription runs on the phone. The transcript goes to the familiar’s provider like a typed
  message. The screen stays awake while you dictate, call or listen. Locking the phone or leaving
  the app ends the call. So do two minutes of silence, or two minutes without news of a reply. The
  reply then appears in the chat. Use **Stop** separately to cancel work on the Mac.
- **Today** shows waiting decisions, drafts and active turns. A shared brief contains the latest
  snapshot for the Mac’s current day, including selected email and Slack details. The phone can
  read it aloud. It cannot start a refresh, change sources, or retrieve earlier days.
- **Phone calls** to other people stay with you. Ask a familiar to include a line such as `Call: +1 212 555 0103` in
  its reply. Tap **Open Phone** to review the number in the system dialer. You decide whether
  to place the call.
- **Inbox** puts time-sensitive approvals first. Allow once, deny, answer a question or dismiss it.
  Lasting permissions can only be granted on the Mac. So can a password or key a familiar asks for:
  the phone shows the request, and you type it in on the Mac.
- **Drafts** lets you edit a message and open it in Mail or copy it to another app. You press
  Send in that app. **Mark sent** records your decision in Grimoire.
- **Alerts** appear in the app while it’s open. To receive alerts while it’s closed, set up the
  [optional push helper](../mobile/push/README.md), build with the matching credentials, then
  turn on alerts in the phone’s settings. Apple or Firebase gets the device token, a fixed message,
  the destination tab and a random ID for this pairing. No chat text, names or brief contents
  are included. Rebuild the helper on each Mac to route alerts to the right Mac. With multiple
  pairings, the phone asks which Mac to open for an older alert that has no pairing ID.

## Build the native apps

From the repository root run `bun install --frozen-lockfile`, then `bun run build:mobile`.
This bundles `phone.html` and its assets into `mobile/www/`. Rebuild after changing the shared UI.
Follow the [iPhone](../mobile/ios/README.md) or [Android](../mobile/android/README.md) build guide.
Device signing and distribution are separate steps. Voice, QR scanning and background push need
the native apps. The browser page ships with the desktop build and needs no mobile installation.

## Connection and access

The Mac listens on port 47621 only while a pairing code or paired phone exists. It binds to the
individual private Wi-Fi and Ethernet IPv4 addresses for HTTPS. Only peers on the same subnet
can use that listener. The Mac keeps the private key in Keychain. Native apps pin the SHA-256
fingerprint of the leaf certificate from the QR code. Bonjour advertises a service identifier
based on the first 16 hex characters of the fingerprint. Discovery never supplies trust.

On Tailscale addresses the Mac checks peers through the signed Tailscale CLI. Traffic uses HTTP
inside the encrypted tunnel. The native apps check the VPN route and refuse redirects.
The web app is only served on Tailscale. Do not forward this port to the internet.

A pairing gives access to the active chats, file upload for supported agents, stopping turns,
decisions and drafts on this Mac. Linked chat is optional. Side chats remain private. Remove a phone in
Settings to revoke access and alerts. You can also unpair while connected. **Forget this Mac**
when offline only clears the app’s local pairing. Remove the phone on the Mac as well.

A phone you remove forgets this Mac the next time it connects. Removing the last phone also closes the
port, so a phone that's away then can't be told. Use **Forget this Mac** on it.

The Mac keeps a separate bearer token for each phone in Keychain. The iOS app uses Keychain.
Android encrypts its copy with a Keystore key. Native code attaches the token to requests so
the bundled page never sees it. In a browser, the token lives in local storage for that origin.

## API

All paths are on port 47621. Responses are JSON. Errors are `{ "error": "..." }` with a 4xx status.
A 401 for a phone you removed also has `removed: true`, and the phone then forgets this Mac. After any
other 401 the phone keeps its pairing and tries again.

| Method and path | Body | Answer |
|---|---|---|
| `GET /` | | The browser app on Tailscale |
| `GET /pair` | | The page a pairing link opens. The code follows the `#`, so it's never sent |
| `GET /api/health` | | `{}` without credentials |
| `POST /api/pair` | `{ code, name }` | `{ token, deviceId, mac }` |
| `GET /api/hello` | | `{ mac, device, deviceId, version, companionVersion }` |
| `POST /api/unpair` | | `{}` |
| `GET /api/today` | | `{ shared, brief }` |
| `GET /api/push` | | `{ available, enabled }` |
| `POST /api/push` | `{ registration: { platform, token } }` or `{ registration: null }` | `{ available, enabled }` |
| `GET /api/inbox` | | `InboxItem[]` |
| `POST /api/inbox/answer` | `{ id, kind, answer }` | `{}` |
| `POST /api/inbox/dismiss` | `{ id }` | `{}` |
| `GET /api/drafts` | | `Draft[]` |
| `POST /api/drafts/:id/send` | `{ to, subject, body }` | `Draft` |
| `POST /api/drafts/:id/discard` | | `Draft` |
| `GET /api/familiars` | | `{ familiars: Familiar[], busy: string[], installId, summon }` |
| `POST /api/familiars` | `{ name, provider, peerId? }` | The new `Familiar` |
| `GET /api/familiars/:id/messages?before=&limit=` | | `Message[]`, oldest first |
| `POST /api/familiars/:id/messages` | `{ text, attachment?: { name, data } }` | `Message` |
| `POST /api/familiars/:id/stop` | `{}` | `{}` |
| `GET /api/familiars/:id/models` | | `{ selected, active, models: [{ id, name, description, isDefault }] }` |
| `POST /api/familiars/:id/model` | `{ model }` | `Familiar` |
| `GET /api/events?after=&wait=` | | `{ seq, epoch, events, reset }` |

`companionVersion` is 2 for Macs that support Today, Stop, file uploads and push registration.
Version 4 adds the model routes. Treat a missing value as version 1. Also check the familiar’s
`acceptsFiles` flag before uploading.

The model routes take familiars on this Mac only, not ACP agents or `peer:` ids. The Mac lists
the provider's models again and refuses a model that isn't on that list. `selected` is the saved
model, or null for the provider's default.

`summon` lists allowed destinations as `{ name, peerId?, online? }`. An empty or missing list
means creation is unavailable. Omit `peerId` for the paired Mac. The server checks permissions
again on submission. Only `codex` and `claude` are accepted. The phone cannot set an SSH host,
choose a folder or grant full access.

Inbox ids travel in the body, since approval ids come from the CLIs and may hold any character. `kind` is the item's kind, so a question's answer can never reach an approval. For an approval, `answer` is `once` or `deny`. `Familiar` is `{ id, name, provider, model, avatar, acceptsFiles, home?, recent? }`.

A file can accompany empty text. Encode the bytes as standard padded base64 without a data URL
prefix. Replies and events include only attachment names, kinds and sizes. Only an authenticated
message POST can exceed 128 KiB, up to 6 MiB for the whole JSON body.

`/api/events` is a long poll that waits up to 25 seconds. Call it first without `after` to get the
current `seq`, then pass the last `seq` you saw. Each event has a `kind` and a `payload`.

- `message` carries a chat message, new or updated.
- `delta` carries `{ agentId, messageId, chunk }` while a reply streams.
- `status` carries `{ agentId, busy }`. `busy: false` means the turn ended.
- `today` signals a change. Read the snapshot again to check current sharing permissions.
- `inbox` signals an inbox change.
- `drafts` signals a change. Refresh the list.
- `familiars` signals a change. Refresh the list.
- `linked` asks phones with linked chat enabled to refresh the list and any open linked chat.
- `chat` carries `{ agentId }`. The familiar switched chats on the Mac, so reload its conversation.

A response with `reset: true` means the phone missed events, so it reloads everything.
