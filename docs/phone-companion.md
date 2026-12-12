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
2. On iPhone, use iOS 17 or later and a device included in the development profile. Connect it to
   the Mac. In Xcode, open **Window > Devices and Simulators**, select the phone and add the IPA
   under **Installed Apps**. Development builds require Developer Mode on the iPhone.
3. On Android 8 or later, transfer and open the signed APK. Dictation needs Android 12 or later
   and an on-device language model. When changing signing keys, unpair before removing a previous
   build. Install the new one and pair again.

The personal builds use in-app alerts only. Keep the packages private, especially the IPA,
which includes the device provisioning profile.

## Connect a phone

1. Keep Grimoire running on a Mac signed in to your account. Connect the Mac and phone to the
   same Tailscale network. In Settings, choose Phone. The Background controls let you start at
   login and keep the Mac awake. A sleeping or logged-out Mac cannot answer.
2. Choose **Show a pairing code**. In the native app, scan the QR code or enter the address and
   eight-character code. In a browser, open the address and type the code. Use a separate code
   for each pairing. Name the device and tap **Pair**.
3. To read the daily brief, enable **Share brief** beside that phone on the Mac. This starts off
   for every phone. Choose **Prepare my day** on the Mac or set an optional read-only schedule.

The QR is generated on your Mac. It contains the address and one-time code. The code expires
after ten minutes or five wrong guesses. There is also a limit of 20 attempts per minute.

## What you can do

- **Chat** shows recent conversations with familiars on the paired Mac. A phone follows each
  familiar’s active chat. Switch threads on the Mac. Tap **Stop**, then **Stop turn** to interrupt
  the reply and cancel queued messages. A stopped action may already have made changes.
- **Files** are available for Claude and Codex running on this Mac. Attach one file up to 4 MiB.
  For larger supported photos up to 32 MiB, the phone tries to make a smaller JPEG and labels it
  before you send. The original stays on your phone. The Mac stores the attachment with the chat.
- **Dictate** puts the transcript into the composer for review. **Voice chat** asks once before
  starting. It sends each utterance when you pause or tap **Done**, reads the reply aloud and
  listens again. Interrupt playback to speak, or end voice chat to stop listening. Transcription
  runs on the phone. The transcript goes to the familiar’s provider like a typed message.
- The screen stays awake while you dictate, use voice chat or listen. Locking the phone or
  leaving the app ends voice mode. Dictation stops after a minute for review. On iPhone, voice
  chat ends after 12 seconds without speech at the start of a recording. Two minutes without
  new output ends voice chat, but the reply still appears in the chat. Use **Stop** separately
  to cancel work on the Mac.
- **Today** shows waiting decisions, drafts and active turns. A shared brief contains the latest
  snapshot for the Mac’s current day, including selected email and Slack details. The phone can
  read it aloud. It cannot start a refresh, change sources, or retrieve earlier days.
- **Inbox** puts time-sensitive approvals first. Allow once, deny, answer a question or dismiss it.
  Lasting permissions can only be granted on the Mac.
- **Drafts** lets you edit a message and open it in Mail or copy it to another app. You press
  Send in that app. **Mark sent** records your decision in Grimoire.
- **Alerts** appear in the app while it’s open. To receive alerts while it’s closed, set up the
  [optional push helper](../mobile/push/README.md), build with the matching credentials, then
  turn on alerts in the phone’s settings. Apple or Firebase gets the device token, a fixed message
  and the destination tab. No chat text, names or brief contents are included.

## Build the native apps

From the repository root run `bun install --frozen-lockfile`, then `bun run build:mobile`.
This bundles `phone.html` and its assets into `mobile/www/`. Rebuild after changing the shared UI.
Follow the [iPhone](../mobile/ios/README.md) or [Android](../mobile/android/README.md) build guide.
Device signing and distribution are separate steps. Voice, QR scanning and background push need
the native apps. The browser page ships with the desktop build and needs no mobile installation.

## Connection and access

The Mac listens on port 47621 only while a pairing code or paired phone exists. It binds to the
Mac’s Tailscale addresses and checks peers through the signed Tailscale CLI. Traffic uses HTTP
inside the encrypted tunnel. The native apps check the VPN route and refuse redirects. Keep
Tailscale connected when using the browser. Do not forward the port to the internet.

A pairing gives access to the active chats, file upload for supported agents, stopping turns,
decisions and drafts on this Mac. Linked Macs and side chats stay out of reach. Remove a phone in
Settings to revoke access and alerts. You can also unpair while connected. **Forget this Mac**
when offline only clears the app’s local pairing. Remove the phone on the Mac as well.

The Mac keeps a separate bearer token for each phone in Keychain. The iOS app uses Keychain.
Android encrypts its copy with a Keystore key. Native code attaches the token to requests so
the bundled page never sees it. In a browser, the token lives in local storage for that origin.

## API

All paths are on port 47621. Responses are JSON. Errors are `{ "error": "..." }` with a 4xx status.

| Method and path | Body | Answer |
|---|---|---|
| `GET /` | | The phone app |
| `POST /api/pair` | `{ code, name }` | `{ token, deviceId, mac }` |
| `GET /api/hello` | | `{ mac, device, version, companionVersion }` |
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
| `GET /api/familiars` | | `{ familiars: Familiar[], busy: string[] }` |
| `GET /api/familiars/:id/messages?before=&limit=` | | `Message[]`, oldest first |
| `POST /api/familiars/:id/messages` | `{ text, attachment?: { name, data } }` | `Message` |
| `POST /api/familiars/:id/stop` | `{}` | `{}` |
| `GET /api/events?after=&wait=` | | `{ seq, epoch, events, reset }` |

`companionVersion` is 2 for Macs that support Today, Stop, file uploads and push registration.
Treat a missing value as version 1. Also check the familiar’s `acceptsFiles` flag before uploading.

Inbox ids travel in the body, since approval ids come from the CLIs and may hold any character. `kind` is the item's kind, so a question's answer can never reach an approval. For an approval, `answer` is `once` or `deny`. `Familiar` is `{ id, name, provider, model, avatar, acceptsFiles, recent? }`.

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
- `chat` carries `{ agentId }`. The familiar switched chats on the Mac, so reload its conversation.

A response with `reset: true` means the phone missed events, so it reloads everything.
