<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="src/assets/icon-night.svg">
    <img src="src/assets/icon-paper.svg" width="128" height="128" alt="Grimoire's icon: a red wax seal pressed with a familiar's face">
  </picture>
</p>

<h1 align="center">Grimoire</h1>

<p align="center">
  Persistent AI familiars for your Mac. Use Codex or Claude, chat through OpenCode, or run a model in Ollama or LM Studio.
</p>

<p align="center">
  <img src="docs/screenshots/chat.png" width="820" alt="A conversation with the Researcher familiar in the Tyrian theme">
</p>

## What it does

- **Familiars** keep their conversation across restarts. Each has an animated avatar that
  blinks, glances, and fidgets when idle, works while busy, smiles when it finishes, and frowns after
  an error.
- **Spells** chain familiars: research, then write, then review. Each step gets the last reply.
  Steps can run together, and a check can send work back, like an editor returning a draft. Click a
  spell in the sidebar to cast it, and open any past cast to see each step.
- **Today** shows active and paused chats, the Inbox count, upcoming rituals and model availability.
  Choose **Prepare my day** for a [read-only brief](#daily-brief).
- **Inbox** brings together questions, approvals and drafts. Filter by type, answer a question,
  review a permission request or edit a draft. You decide what to send.
- **Rooms** put you and 2 to 8 familiars in one thread. Mention a familiar as `@Name` to ask it, or
  write without a mention and whoever replied last answers. One familiar replies at a time. A familiar
  hands off by mentioning another in its reply, and the room shows the handoff. After 6 replies in a
  row the room pauses until you write again. Each familiar answers on its own session for the room,
  reads what was said since its last turn, and every reply can show exactly what it was sent.
- **Memory** carries rules, facts, and project notes from one chat to the next, for each familiar and each coven.
- **Skills** are SKILL.md instructions for one kind of task, the format Claude Code and Codex read
  on their own. Add them in Settings, Skills, turn each on per familiar, and familiars save their own
  after they solve something they'd do again.
- **Ledgers** keep each familiar's goal, status, and what it's waiting on. A familiar gets its ledger
  when a chat starts and updates it with `update_ledger`; you edit it in the strip under the chat bar.
- **Rituals** send a familiar the same message, or cast a spell, on a schedule, like a morning summary.
  A ritual can also run when something happens: a pull request opens in a GitHub repo (through `gh`),
  a file or folder in your home folder changes, new mail reaches the Mail app's inbox, new unread
  mail reaches a label in the connected Gmail, someone mentions you in the connected Slack, or something
  POSTs to the ritual's private webhook on `127.0.0.1:47615`. The message says what set it off.
  Saving or restarting never runs one, and each runs at most once a minute.
- **Check-ins** wake a familiar every so often during the hours you pick. It looks over its ledger,
  open questions, recent rituals, and today's drafts, and asks you or drafts something only when
  something needs you. A check-in that finds nothing leaves no trace.
- **Covens** group familiars. Home's summoning circle shows everyone or one coven at a time, with
  lines for the spells between familiars and gold arcs for their rituals.
- **Themes** come as seven built-in inks, and you can edit or write your own as JSON.
- **Familiars make things too.** Ask one for "a spell that…" or "a theme that feels like a rainy
  library" and it saves it through Grimoire's own tools, credited to it.
- **The vault** keeps logins, API keys, cards, and passkeys in your macOS Keychain. Familiars can use a
  secret in a command without ever seeing it, and Grimoire asks you first. When a familiar needs one
  that isn't there, it asks and you type it into a private card.
- **Connectors** let familiars use hosted MCP servers. The [catalog](docs/integrations.md) in Settings has 81,
  including Linear, Notion, Atlassian, Figma, Stripe, Todoist, Miro, Dropbox, Granola, Attio, GitLab,
  and PostHog, with a search box. You can also paste any server's URL. Then sign in with your own
  account in the browser. You don't need a developer account: Grimoire registers itself with the
  server, or, at a server that takes [Client ID Metadata Documents](docs/oauth/client-metadata.json),
  uses that document's URL as its client id. That document isn't published yet, so a server that only
  takes the document, like Dovetail, says so instead of signing in. Turn each connector on per
  familiar in its settings. Sign-ins stay in your Keychain, and Grimoire adds them to each request
  itself, so familiars never see them. Set up [Gmail and Slack](docs/mailbox.md) in
  **Settings > Channels** for Today, read tools and rituals. GitHub, Render and X take a token you make yourself. Connectors run
  through this Mac, so remote familiars don't get them yet. Importing a template that names apps like
  Linear or Jira suggests the matching connectors. To check that every catalog server still offers
  sign-in, run `cargo test catalog_servers_offer_sign_in -- --ignored --nocapture` in `src-tauri`.
- **Mac apps** let familiars use Calendar, Reminders, Contacts, Mail, and Shortcuts on this Mac,
  including Google, Outlook, and iCloud accounts you added to Calendar and Mail, with no sign-in.
  Turn each app on per familiar in its settings. Adding an event or reminder, or running a Shortcut,
  asks you first. See [Mac apps](#mac-apps).
- **[Local servers](docs/local-connectors.md)** connect Claude and Codex to programs installed on
  this Mac, including Convex, shadcn/ui and Mailgun. Grant access per familiar. A server runs
  outside the chat sandbox and may allow writes or sends without further approval.
- **Drafts** let you edit email, messages and posts before you send them. The built-in
  [Discord and WhatsApp channels](docs/chat-channels.md) require confirmation of the destination
  and text on this Mac. Third-party connectors have their own permissions.
- **[Mission control](docs/recovery.md)** on Today lists running and queued turns and work cut
  short by a restart. Retry puts your text in the composer for review.
- **[Reports and media](docs/outputs.md)** open in chat for local workspaces. View the files
  a familiar makes and switch between bars and lines for CSV files and tables in replies.
- **The dock** pins your familiars to the edge of the screen, so you can chat without opening
  the main window. Pick which familiars it shows in Settings, General; new ones show up until you
  turn them off.
- **Quick Ask** opens a small panel from any app with ⇧⌘Space. Pick a familiar, ask it something,
  watch the reply stream in, or answer what's waiting in the inbox. Change or turn off the shortcut in
  Settings, General. It needs no Accessibility or Input Monitoring permission.
- **[Point and Chat](#point-and-chat)** lets you pick something on the screen and ask a familiar
  about it. Press ⌥Space or choose **Point and Chat** in the menu bar.
- **Background mode** runs Grimoire on an always-on Mac with no window and no Dock icon. It can
  start at login and keep the Mac awake, so rituals, the phone, and linked Macs keep working. See
  [Background mode](#background-mode).
- **Helpers** take long jobs. A familiar calls `start_helper` and keeps chatting while a helper works
  in a hidden chat, on a fresh session with the familiar's model, workspace, and access. The result
  comes back as a message labeled "Helper <label>", which starts the familiar's next turn. Up to 3 run
  at once, each for at most 30 minutes, and a helper can't start helpers or message other familiars.
  The helpers button in the chat header shows each one's status, time, and transcript, with a Stop
  button. Helpers still running when Grimoire quits show as interrupted at the next launch.
- **A browser of its own.** A familiar opens pages with `browser_open`, then reads, clicks, and types
  with `browser_read`, `browser_click`, and `browser_type`. It runs in a headless Chromium with a profile
  folder for that familiar, so it never opens a window on your screen or touches your own browser, and
  sign-ins stay between sessions. The Browser button in the chat header shows the page live. For a
  sign-in or a 2FA code, press Take over: your clicks, scrolls, typing, and pastes go to the page, and
  the familiar's browser tools wait until you press Hand back. A passkey you add on a site while you
  have control goes in the [vault](#passkeys), and the familiar signs in with it through
  `browser_passkey` once you allow it. Grimoire uses Chrome, Chromium, Edge,
  Brave, Playwright's Chrome for Testing, or Helium, in that order, or the browser `GRIMOIRE_BROWSER`
  points to. Only http and https pages open. Up to 4 run at once, each closes after 15 idle minutes,
  and deleting a familiar deletes its profile.
- **Voice** dictation in the composer uses macOS speech recognition.
- **Calls** let you talk with a familiar on this Mac. What you both say stays out of the chat, and it
  posts there only what's worth keeping. The gear in the call bar picks the microphone and the
  familiar's voice. Speech is turned into text on this Mac.
- **Your phone** can pair with several Macs over your local network or Tailscale. Chat lists
  their familiars together. Turn on Summon for a phone to let it create familiars. You can also
  review decisions and drafts, stop a turn and read a shared brief.
  See [Pair your phone](docs/phone-companion.md) for setup and native builds. With Agent access on,
  an agent such as Claude Code can [make a pairing link](docs/phone-companion.md#pair-without-opening-the-mac)
  while the Mac is locked.
- **Telegram** reaches your familiars from a bot you make with @BotFather, with no Tailscale and no
  open port. Chat with a familiar, answer its questions, close drafts, and get alerts there. See
  [Telegram](#telegram).
- **Outside agents** like Grok Bot and Claude Code can message your familiars and read their replies
  over MCP. Each app signs in with a code you make in Settings, which sets what it may do. See
  [Outside agents](docs/outside-agents.md).
- **Remote familiars** run on another computer over SSH, like a Mac Studio at home or a Raspberry
  Pi, while the menu bar app on your laptop drives them. See
  [Familiars on another computer over SSH](#familiars-on-another-computer-over-ssh).

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/themes.png" alt="The theme picker in Settings, in the light Lapis theme"></td>
    <td width="50%"><img src="docs/screenshots/theme-editor.png" alt="The theme editor with color pickers and a live preview"></td>
  </tr>
  <tr>
    <td>Seven inks, each with a dark and a light version.</td>
    <td>Edit any color and watch the whole app change as you go.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/familiar-theme.png" alt="A theme called Rainy library, made by the Researcher familiar"></td>
    <td width="50%"><img src="docs/screenshots/cast-spell.png" alt="Casting the Topic brief spell"></td>
  </tr>
  <tr>
    <td>A theme a familiar made, with its own CSS.</td>
    <td>Casting a spell from the sidebar.</td>
  </tr>
</table>

## Install

Download the `.dmg` from the [latest release](https://github.com/dev-talix/grimoire/releases/latest),
open it, and drag Grimoire to Applications. The app is signed and notarized, so it opens without a
warning. You don't need Bun or Rust.

On first launch, a setup wizard checks for the Codex and Claude command-line tools. It can install
either one: Claude with Anthropic's installer, and Codex with Homebrew, or npm when Homebrew isn't
there. Choose **Sign in** and finish in your browser. Grimoire checks the account again
automatically. Pick a starter familiar (Researcher, Writer, Code helper, or Planner) and Grimoire
summons it with workspace-only access. "Skip setup" goes straight to the summon form.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/onboarding-tools.png" alt="The setup wizard checking for Codex and Claude, with Sign in and Install buttons"></td>
    <td width="50%"><img src="docs/screenshots/onboarding-starter.png" alt="Picking a starter familiar: Researcher, Writer, Code helper, or Planner"></td>
  </tr>
</table>

Grimoire checks for a new version once a day. Release builds download it, check its signature
against the key built into the app, and install it; the sidebar then offers "Restart to use" the new
version. Turn this off in Settings, Updates.

## Models and plans

Open **Settings > Models & plans > Accounts** to see connected providers and their limits.
Select a row for the version, setup instructions or Claude billing. Choose **Sign in** to
start the provider's login. If the browser doesn't open, use **Copy sign-in link** when
available. **Cancel** stops the pending login.

The default provider applies only to new familiars on this Mac. Claude's **API key** setting
uses your environment and can incur separate charges. See [Claude billing](#how-it-works).

**Antigravity, Grok Build, OpenCode and Muse Code** work with files, commands, images, Grimoire's
tools and hosted connectors too, on the subscription or keys you use them with. Install the ones you
want and click **Sign in** on their rows in Models & plans. For OpenCode 2, use
`/connect` in OpenCode and refresh Accounts. See [how the agents differ](#other-coding-agents).

For **chat providers via OpenCode**, install [OpenCode](https://opencode.ai) 1 on this Mac.
In **Settings > Models & plans > Cloud chat**, search for OpenCode Zen, Google Gemini, xAI Grok,
DeepSeek, OpenRouter, Mistral, Groq, Moonshot AI, Z.AI or MiniMax. Choose **Connect** and
follow the prompts. Zen also lists some free models without sign-in.
OpenCode stores your credentials. Grimoire ignores API keys in its environment for these chats.

Summon a familiar and choose a provider and model. To switch models, click the model name
below the chat box and search by name or ID. OpenCode sends the provider your message,
up to 12 recent exchanges and the familiar's memory. The provider may charge for usage.
These familiars can't use files, tools or remote hosts. If the model disappears or OpenCode
can't confirm that tools are off, Grimoire stops the turn before sending your message.

### Switch a familiar's provider

Open a familiar's settings, choose another **Provider** and model, then click **Save changes**. It keeps
its name, look, coven, workspace, memory, skills, connectors, budget, rituals and chats. The form says
what stops working on the new provider before you save. Those settings stay, and work again if you
switch back:

- Local connectors, check-ins and chat reviews need Codex or Claude. So does a familiar on another
  computer, which can switch only between those two.
- Chat-only providers can't use files, commands, apps, connectors, skills, projects or attachments.

The new provider starts a session of its own in each chat. Your next message there carries the text of
the latest messages, up to about 24,000 characters, with long ones cut. It leaves out older messages,
attached files and what tools returned. The same happens when you switch back, because Grimoire
doesn't return to the earlier session. In a room, the familiar reads the room again on its next turn.

The open chat shows a line like "Switched to Claude" where the new provider takes over.

You can't switch while the familiar is replying in a chat or a room, or during a check-in. Wait for it to
finish or stop it first. A helper that's already running finishes on the old provider.

### Other providers

For **ACP agents**, open **Settings > Models & plans > ACP > Browse agents**. Search the
[ACP Registry](https://agentclientprotocol.com/get-started/registry) or choose **Local ACP command**.
Review the executable and arguments before adding it. Install the executable or package runner
on this Mac and sign in through Terminal. Registry entries that use `npx` or `uvx` can download
the listed package version on first use. Other entries need an installed binary. Keep secrets
out of arguments because Grimoire stores the command in plain text on this Mac.

Choose **ACP** when summoning a familiar, select a saved agent and turn on **Allow full access**.
Only use agents you trust. The agent runs with your Mac account's permissions, including during
scheduled turns. It can change files outside its workspace, run commands and send data over the
network. Grimoire declines ACP permission requests, but the agent can use its own tools.
Choose a workspace folder when creating the familiar, or let Grimoire create one in `~/Grimoire`.
Each turn starts a fresh ACP v1 session with the agent's default model, recent chat and memory.
After five minutes Grimoire asks the agent to cancel, then stops the process two seconds later.
To switch agents or disable access, click the agent name below the chat box. Both actions stop
active turns when you save. Removing an agent stops its familiars until you select another
agent and grant access again.
Backups omit the commands and imported ACP familiars start disabled.

For **GitHub Copilot**, install [OpenCode](https://opencode.ai) 1, choose **Sign in** on the
GitHub Copilot row and enter the device code on GitHub.com. Then choose a named model.
Grimoire checks the GitHub sign-in and the tool permissions before sending text. If it can't verify
either one, the chat pauses. The model receives your text, recent chat history and the familiar's
memory. It can't use attachments, workspace tools or remote hosts. Grimoire doesn't have a Copilot
usage meter. Check [GitHub's usage limits](https://docs.github.com/en/copilot/concepts/billing-and-usage/individuals/usage-limits)
before enabling paid usage beyond your allowance.

For local chat, download a chat model in Ollama or LM Studio and start its local server.
Check **Settings > Models & plans > Local** to see which models are available.
You can skip first-run setup. Summon a familiar, select the provider, then choose a downloaded
model. Use the model name below the chat box to change models on that provider.

- Grimoire checks Ollama at `127.0.0.1:11434/api/tags` and LM Studio at
  `127.0.0.1:1234/api/v1/models`. It skips entries marked as cloud models and sends text
  to the same server's `/v1/chat/completions` endpoint without a provider key.
- Local chat uses the familiar's memory and up to 12 recent exchanges from the current chat.
  Local models can't call tools, read files, use connectors, run check-ins, or take attachments.
  They need a server on this Mac. Grimoire doesn't start the server or download models.
- If a provider reports a limit or a local model becomes unavailable, Grimoire pauses the
  prompt and queued messages. It won't switch providers or billing methods. After the limit
  resets or the model is available, click **Edit and retry** on a text prompt and send it again.
- Older versions can't read familiars that use these providers. Save a backup before creating
  a local familiar if you may need to return to an older version.

## Build from source

You need [Bun](https://bun.sh) and Rust. Install the CLI of each provider you want to use, such as
`codex` or `claude`, and sign in. Grimoire reads `PATH` from your login shell when you open it from Finder.

```sh
bun install
bunx tauri dev                    # development
bunx tauri build --bundles app    # src-tauri/target/release/bundle/macos/Grimoire.app
```

`tauri build` signs the app with the Developer ID certificate named in `src-tauri/tauri.conf.json`,
which has to be in your keychain. Local builds have no updater key, so their Updates page opens the
release page instead of installing. To notarize a build for other Macs by hand, save an App Store
Connect API key once as a keychain profile, then submit and staple:

```sh
xcrun notarytool store-credentials grimoire-notary --key AuthKey_<id>.p8 --key-id <id> --issuer <issuer-id>

cd src-tauri/target/release/bundle/macos
ditto -c -k --keepParent Grimoire.app /tmp/Grimoire.zip
xcrun notarytool submit /tmp/Grimoire.zip --keychain-profile grimoire-notary --wait
xcrun stapler staple Grimoire.app
```

### Releasing

Bump the version in `package.json`, `src-tauri/Cargo.toml`, and `src-tauri/tauri.conf.json`, merge,
then push a tag such as `v0.5.0`. The Release workflow (`.github/workflows/release.yml`) builds a
universal app, signs and notarizes it, signs the update, and saves a draft release with the `.dmg`,
the update archive, and `latest.json`. Publish the draft to ship it: installed copies only see
published releases.

The workflow needs these repository secrets:

| Secret | What it holds |
|---|---|
| `APPLE_CERTIFICATE` | The Developer ID Application certificate and private key, exported as `.p12` and base64-encoded |
| `APPLE_CERTIFICATE_PASSWORD` | The password set when exporting the `.p12` |
| `APPLE_SIGNING_IDENTITY` | The certificate's name, like `Developer ID Application: Name (TEAMID)` |
| `APPLE_API_ISSUER` | The App Store Connect API issuer ID, for notarization |
| `APPLE_API_KEY` | The App Store Connect API key ID |
| `APPLE_API_PRIVATE_KEY` | The contents of that key's `AuthKey_<id>.p8` file |
| `TAURI_SIGNING_PRIVATE_KEY` | The updater private key from `bunx tauri signer generate` |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Its password, if it has one |

It also needs the repository variable `TAURI_UPDATER_PUBKEY`, the public key that `tauri signer
generate` prints. It isn't secret. Keep the private key safe: losing it means installed copies can't
update to builds signed with a new one.

Shortcuts: ⌘K opens the command palette, ⌘N summons a familiar, ⌘, opens Settings, and ⌘1 to ⌘9 open
a familiar.

## Familiars

Build a familiar's avatar in the avatar studio: pick a style, a shape, one of three eye styles, and
any color. There are 36 shapes in four styles:

- **Outline**: orbit, spark, cloud, drop, ears, classic, owl, candle, tome, cauldron, crystal ball, bat
- **Flat**: sprout, ghost, bloom, star, toadstool, frog, cactus, fox
- **Felt**: pompom, yeti, bunny, bear, cyclops, gremlin, brick, lamb
- **Machines**: telly, astro, toaster, walkie-talkie, handheld, alarm clock, rover, kettle

Every shape blinks, looks around, and shows when it's working, happy, or worried. Many have their own
moves, like the candle's flame, the toaster's toast, or the kettle's steam. All motion stops when macOS
Reduce Motion is on. The avatar's color tints that familiar's chat.

<p align="center">
  <img src="docs/screenshots/familiars.png" width="820" alt="Six familiars on the home circle: an owl, a candle, a tome, a cauldron, a crystal ball, and a bat">
</p>

The owl, candle, tome, cauldron, crystal ball, and bat [in every mood](docs/screenshots/familiar-states.gif).

The gear in the chat header changes a familiar's avatar, name, model, effort, or access, or deletes
it. The model chip in the composer shows the model it is running and switches it.

**Access.** "Workspace only" keeps Codex in its `workspace-write` sandbox. Claude runs in
`acceptEdits` mode, so it can edit files there, and asks you before every command. "Full access" uses
Codex `danger-full-access` and Claude `bypassPermissions`, which ask only where your
[Permissions](#permissions) rules say to.

### Other coding agents

Antigravity, Grok Build, OpenCode and Muse Code run through the
[Agent Client Protocol](https://agentclientprotocol.com). Grimoire starts the CLI for each turn and
answers its questions.

- **Workspace only** lets them read, and edit files in the workspace. They ask you before every
  command, web page, hidden file and file outside the workspace, whether to read or to change it.
  Searching the workspace can still show lines from its hidden files, and Antigravity reads the temp
  folder without asking. Muse Code's own sandbox decides about files instead: it can read any file and
  also write in the temp folder, but nowhere else.
- **Full access** goes ahead without asking, except where your [Permissions](#permissions) rules say to ask.
- What you've already allowed in the CLI's own global settings stays allowed.
- They run on this Mac only, without SSH, linked Macs, check-ins, chat reviews or local connectors.
  You can't summon them from the phone or import a template onto them.
- When another familiar asks one something, Antigravity and OpenCode answer from a copy of the main
  chat. Grok Build and Muse Code answer from the familiar's memory.
- A command left running in the background ends with the turn.
- Grok Build's plan mode, question form, schedules and workflows are off, because they need its own window
  or outlast the turn.
- OpenCode 1 can start sub-agents only with full access and no Permissions rules, because their questions
  don't reach Grimoire. OpenCode 2 can't start any, because they'd outlast the turn.
- Muse Code gets Grimoire's tools and connectors only in a folder with no `.mcp.json` or `.muse` in it
  or above it. Trusting such a folder would start the programs those files name.
- Muse Code doesn't report tokens, and OpenCode 1 reports only a turn's last step, so Usage and budgets
  count less than they used.

### Familiars on another computer over SSH

Pick "Another computer over SSH" under "Runs on" when you summon a familiar, and enter an SSH
destination like `me@studio.local`, `pi@raspberrypi.local`, or a `Host` alias from `~/.ssh/config`.
The other computer can be a Mac or a Linux machine, including a Raspberry Pi on 64-bit Raspberry Pi
OS. Grimoire runs the CLI there with the system `ssh` and talks to it over the same stdio stream it
uses locally. Everything it runs there is POSIX shell, so nothing of Grimoire's gets installed on the
other computer. Set it up first:

1. Turn on SSH. On a Mac, that's Remote Login in System Settings, General, Sharing. On Raspberry Pi
   OS, turn on SSH in Raspberry Pi Imager or with `sudo raspi-config`.
2. Make `ssh <destination>` work from Terminal with a key, without a password prompt. Grimoire runs
   ssh with `BatchMode=yes`, so it can't answer prompts. Connect once in Terminal to accept the
   host key.
3. Install Codex or Claude on that computer and sign in there. Grimoire runs it from a login shell
   (`$SHELL -lc`), so PATH includes what your `.zprofile`, `.bash_profile`, or `.profile` adds. When
   the CLI isn't there, as with one installed through nvm, Grimoire also takes PATH from an
   interactive shell (`.zshrc` or `.bashrc`).

"Check connection" in the form shows whether the computer answers and where `codex` and `claude` are
on it. The workspace is a path on that computer, a full path or one under `~/`, and defaults to a new
folder in `~/Grimoire` there. Grimoire creates it when you summon the familiar.

If the computer doesn't answer when you summon the familiar, Grimoire still saves it, and its host
badge says "Setup pending". Grimoire finishes the setup the next time that computer answers: before
the familiar's next turn, in a background retry every three minutes, or when you press "Check
connection" in its settings. Other errors, like a workspace path the computer refuses, still stop
the summon. When a chat turn, ritual, spell step, or side conversation can't reach the computer, the chat
shows a plain "that computer is offline" message instead of the ssh error, and the badge says "Offline"
until a later try gets through. A key ssh refuses or a changed host key still shows ssh's own
message, since you have to fix those yourself.

What doesn't cross machines yet: Grimoire's tools (saving memory, making spells and themes, the
vault, Mac apps, and asking other familiars) need a socket on this Mac, so remote familiars run without them.
Skills live on this Mac too, so remote familiars don't get them.
They still get their memory when a chat starts, and other familiars can still ask them. Attachments
are refused, and Finder can't open the workspace. The host can't be changed after you summon the
familiar. Your Permissions rules still apply, since Codex and Claude ask Grimoire over the same
stream.

#### Offload work to a Raspberry Pi

Give a research familiar a workspace on a Pi to run scripts, download files and process data
there. You can share one Pi across familiars or give each its own computer. The CLI on the Pi
contacts the model provider. Grimoire on the Mac starts each turn and keeps the chat and memory.

Use 64-bit Raspberry Pi OS and follow the SSH steps above. Choose a dedicated user account on
the Pi and sign in to the CLI there. In the Mac app, choose **Another computer over SSH**, enter
the account and hostname, then press **Check connection**. Verify that Grimoire found your CLI
before you summon the familiar.

Keep the Mac awake and Grimoire running. SSH does not install Grimoire on the Pi or give the
familiar Grimoire's browser or desktop controls. A Claude familiar with workspace access asks you
before every command. Check the provider and permissions before assigning a task that needs them.

For the proposed standalone version, see [Grimoire on Raspberry Pi](docs/raspberry-pi.md).

### Linked Macs

Two Macs running Grimoire on the same Tailscale tailnet can link, with no SSH. Each familiar lives
on one Mac, its home, which keeps its chats, memory, ledger, and rituals. Every linked Mac lists it
with its home Mac's name, shows its chat as it streams, and can send it messages and stop its turns.
Only the home Mac can edit it. Any linked Mac can delete it, and the home Mac then deletes it the
same way it would locally. Deleting needs the home Mac online. A linked Mac can also summon a new
familiar on another Mac, which then becomes its home.

To link, make a pairing code on one Mac, then enter that Mac's Tailscale name or address and the
code on the other. A code is 8 characters, works once, lasts 10 minutes, and dies after 5 wrong
tries. Unlinking on either Mac removes the link from both. If the other Mac is offline, it keeps its
side. Once it's back, its Settings says it isn't linked here until you unlink it there too. Only
Unlink removes a link: a Mac that's told it isn't linked keeps trying, and reconnects by itself if
that was temporary, like a second copy of Grimoire answering for the other Mac.

Grimoire asks the Tailscale CLI (`tailscale status --json`) for this Mac's addresses and its peers,
listens on port 47620 on those addresses only, and drops connections from any address Tailscale
doesn't list as a peer. It also sends a token or pairing code only to an address Tailscale lists.
It checks again every minute and moves to new addresses when they change. Without the CLI, it falls
back to tailnet-range addresses (100.64.0.0/10 and fd7a:115c:a1e0::/48) on Tailscale's own tunnel
interfaces, never Wi-Fi or Ethernet, since ISPs and hotspots use 100.64.0.0/10 too. Tailscale
encrypts the traffic. Each pair of Macs shares a token each way, kept in the Keychain. A linked Mac
can only list familiars, read and send chat messages, stop turns, summon familiars that run on
the home Mac itself with workspace access, and delete the home Mac's familiars. It can't reach the vault, approvals, settings, memory, or
Grimoire's tools. Attachments don't cross yet. When a linked Mac is offline, its familiars stay
listed as of the last time it answered. When it reconnects, it catches up on what it missed, or
reloads open chats if it missed too much or the other Mac restarted. Switching chats on the home Mac
reloads that familiar's chat on linked Macs.

Familiars can ask and message familiars on a linked Mac too (see below). The asking Mac runs its own
checks and approval prompt, then the home Mac runs the side conversation and sends the reply back to
that Mac only. A familiar asking from another Mac gets no tools, vault, or settings on the home Mac.

## Point and Chat

1. Move the pointer to the display you want. Press **⌥Space** or choose **Point and Chat** in
   Grimoire's menu bar. Change or disable the shortcut in **Settings > General** if another
   app uses it. Quick Ask still opens with **⇧⌘Space**.
2. Hover to see what the familiar will get. Click to select the highlighted item, or drag to
   choose an area. The app underneath won't receive the click. Hold **⌘** to pick more items,
   up to ten. Use the × by a label to remove it. **Esc** cancels the whole selection.
3. Type a question or use the microphone to dictate. Click the face to change familiars. Press
   **Return** to send. Quick Ask opens the conversation next to your selection. Click the source
   name above your message to see what went with it.

In **System Settings > Privacy & Security**, allow Grimoire **Accessibility** to recognize controls
and read their labels, and **Screen Recording** for images on macOS 14 or later. If an app doesn't
describe an item, the outline shows a small area around the pointer instead. Drag for a precise crop.
Grimoire leaves out the text of an item partly covered by another window. It skips controls it
recognizes as password fields. Check the outlines for private information before sending. A screenshot
can include anything visible inside the outline.

Selections stay in memory until you send. The message includes the app name and available text.
Familiars that accept images also receive the [cropped images](#attachments). Text-only and SSH
familiars need readable text for each selection. As in Quick Ask, familiars on linked Macs aren't
listed. Picking an item doesn't give the familiar control of your Mac.

## Attachments

Drop files on the chat, paste a screenshot, or click the paperclip in the composer. You can attach up
to 10 files to a message, and each file can be up to 20 MB. The composer shows images as thumbnails
and other files as chips, each with a button to remove it.

- **Images** (PNG, JPEG, GIF, WebP) go to the model as images: Codex gets a `localImage` input, and
  Claude gets a base64 image block next to the text.
- **Other files** are copied into the familiar's workspace under `attachments/<message id>/`, and
  Grimoire adds their paths to the end of the message, so the familiar reads them with its own tools.
  "Workspace only" access covers this.

Grimoire keeps a copy of every attachment in `attachments/<message id>/` in its data folder. Sent
messages show their attachments, and clicking one opens it in its default app. A queued message keeps
its attachments until it runs. Deleting a familiar deletes its stored attachments, but not the
copies in its workspace.

## Familiar tools

Codex, Claude, Antigravity, Grok Build, OpenCode and Muse Code familiars on this Mac can use these tools in their main chats. Changes to the tools a familiar can use take effect on its next turn.

- Ask for a [reminder or recurring ritual](docs/chat-scheduling.md) in chat. Review the prompt and time before saving. Manage both under **Rituals**.
- In **Tools > Projects**, [choose which familiars can share files](docs/projects.md). Recipients can accept or decline individual transfers.
- In **Tools > Chief of staff**, [assign a goal](docs/chief.md), choose workers and limit how many tasks the chief can hand off.
- In **Tools > Marketplace**, [review a proposal from chat or start from a template](docs/collections.md). You can also share a familiar as a file.
- In **Tools > Computer**, choose which familiars can request [control of your Mac](docs/computer.md). Approval lasts at most one turn. You can take over or stop control at any time.

## Chats and the palette

Each familiar keeps a list of chats. The chat header shows the current chat's title, which comes from
the first message you send in it. Click the title to filter past chats, open one, rename or delete it,
or start a new chat (the pencil button does that too). Opening an older chat picks its conversation
back up: your next message resumes that chat's Codex thread or Claude session, unless you
[switched provider](#switch-a-familiars-provider) since. Deleting the open chat
switches to the newest one left. You can't switch chats while the familiar is replying. Rituals and
spells post into the familiar's current chat.

⌘K opens the command palette anywhere in the main window. Type part of a name to jump to a familiar,
cast a spell, open Home, Rituals, or a Settings section, or run an action: summon a familiar, start a
new spell, or start a new chat with the familiar you're in. From two letters on, it also searches the
text of every message you sent and every reply, and shows the familiar, the chat, and the matching
words. Picking a message opens its chat and scrolls to it. Arrow keys move, Enter opens, Esc closes.

## Daily brief

In **Home > Today**, choose **Prepare my day**. Only Grimoire is selected at first. Choose your
sources and click **Save & prepare**. Each source can return up to eight items. A failed check
shows a reason. **Retry unfinished** checks only incomplete sources from today, keeping completed
results. If you remove an unfinished source, choose **New brief** to use your new selection.

- **Grimoire** counts open decisions and drafts and lists today's remaining rituals.
- **Calendar**, **Reminders** and **Apple Mail** use this Mac's permissions. They show remaining
  events, overdue or due-today reminders and inbox headers from the last 24 hours. Open Mail before
  checking it. These settings don't grant app access to familiars.
- **Gmail** and **Slack** have setup guides under **Settings > Channels**. Gmail needs a Google
  Desktop OAuth client with the Gmail API enabled. It uses `gmail.metadata` for subjects and
  senders of unread inbox messages. Slack needs a user token with `search:read` to find recent
  mentions. Use **Preview** to test a connection. The same connections can give chosen familiars
  read tools and run rituals; see [docs/mailbox.md](docs/mailbox.md). Credentials live in Keychain. Disconnect removes
  them locally. Revoke the connection at the service to end access there.
- **GitHub**, **Linear** and **ClickUp** use the signed-in catalog entries in **Settings > Connectors**.
  They look for pull requests awaiting your review, assigned issues and open assigned tasks.
  A custom server with the same name can't supply a brief.

The brief runs fixed read-only queries. It doesn't call a model or send messages. **Sources & schedule**
lets you turn on one check per local day while Grimoire is running. If you open Grimoire after the
scheduled time, it checks that day only. Choosing a time that already passed starts tomorrow.
**History** keeps the 14 latest briefs in the local database, including saved titles and snippets.
Disconnecting a source leaves earlier briefs intact. Open a brief and choose **Delete** to remove it.

## Covens and the circle

**Home > Circle** seats your familiars around a summoning circle. A curved line joins two familiars for each spell
that hands work between them (hover it for the name), a gold arc on the outer ring marks a familiar
with rituals, and a working familiar glows with a line from the center.

A coven is a named group of familiars, and each familiar sits in one at most. The chips above the
circle switch between everyone and one coven; "All" seats each coven together under a labeled arc.
Create a coven with the + chip, change its name and familiars with "Edit", or pick a familiar's coven
in its settings. The sidebar groups familiars by coven, with the rest under "Unbound", and
`list_familiars` tells familiars which coven each one is in.

## Memory

Open **Memory** in a chat header. Choose who should know something before you save it.

- **Private** belongs to one familiar. A review can add or correct notes here.
- **Coven** is for group knowledge. Current members can use the same rules, facts and project
  decisions. You can also edit these from Home. A review never publishes a private note to a coven.
- **All familiars** holds preferences only you can edit, like your time zone. Every familiar managed
  on this Mac receives these rules, including ones that use remote providers. Keep secrets out.

A familiar starts a chat with the rules for each scope. To make a message a rule, hover over
your message and click the book. Each entry has a date and author and holds up to 1,000
characters. Each familiar and each coven has 128 KB, including up to 16 KB of rules. Shared
preferences have a separate 16 KB. The ledger still holds the current goal, progress and next step.

Small memories up to 2 KB load in full. For larger memories, Grimoire selects up to five related
facts or project notes per scope for each direct message you send. It checks keywords across
all notes. On Macs with an offline sentence model for your language, it also checks meaning,
starting with recent notes. Grimoire never downloads a model or sends text away for ranking.
The model you chose receives the selected notes along with your message. Claude and Codex get
the full set of rules when starting a chat. Text-only providers get a fresh copy on every turn.

Local Claude and Codex familiars can use these tools:

- `read_memory` lists entries with ids. Give it a `query` to find related facts and project notes.
- `remember` saves a `fact`, a `rule` or a `project` note with a project name. Both tools default to
  the familiar's own memory. Use `scope: "coven"` for group knowledge. `forget_memory` finds an id
  in either scope. These tools cannot change preferences for all familiars.
- `search_chats` searches the familiar's past chats by keyword and checks rooms it belonged to.
  It can also look for related messages in its last 100 completed chat messages when no words
  match, or with `related: true`. It returns up to 20 excerpts. Other familiars' chats and hidden
  sessions stay out of the results.

**Recent changes** shows the last 12 changes a familiar made, with the source chat for reviews.
You can undo individual changes. If you edit the same note yourself, your edit takes precedence.

Grimoire stores entries in `memory/` under its data folder, in `<familiar id>.json`,
`coven-<coven id>.json` and `user.preferences.json`. Earlier Markdown files become facts on
first edit and the originals stay as `.md.bak`. Backups include familiar and coven entries.
Preferences for all familiars, undo history and pending skill suggestions stay on this Mac.
Deleting a familiar or coven removes its memory.

## Skills

A skill is a folder with a SKILL.md: frontmatter with a `name` and a `description`, then
instructions in Markdown, plus any files beside it, like a script or a reference page. It's the open
[Agent Skills](https://agentskills.io) format, so skills written for Claude Code or Codex work as
they are. The CLI reads each description to decide when a skill fits, then follows its
instructions.

```markdown
---
name: weekly-report
description: Writes the weekly report from merged pull requests. Use when asked for the weekly report.
---

1. List the pull requests merged since last Monday with `gh pr list --state merged`.
2. ...
```

Settings, Skills lists the library: each skill's description, who made it, and which familiars have
it on. Click one to read every file. Add a skill by pasting a SKILL.md, picking a folder, or pasting
a GitHub link to a SKILL.md or to a skill's folder, like
`https://github.com/owner/repo/tree/main/skills/pdf`. Grimoire shows every file in full before it
saves anything. It brings text files only, up to 50 files and 1 MB per skill, and leaves out hidden
files and links. GitHub links are read over https from github.com and raw.githubusercontent.com,
without a sign-in, so the repository has to be public. A name you already have gets "-2". New
skills start turned off for every familiar; turn each on in a familiar's settings.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/skills.png" alt="Settings, Skills: the library with who made each skill and which familiars have it on"></td>
    <td width="50%"><img src="docs/screenshots/skills-import-preview.png" alt="Adding a skill from GitHub: every file shown in full before saving"></td>
  </tr>
  <tr>
    <td>The library, with who made each skill and who has it on.</td>
    <td>An import shows every file before anything is saved.</td>
  </tr>
</table>

Familiars have three tools for skills:

- `list_skills` shows the skills a familiar has on and the rest of the library, with who made each.
  A skill someone else wrote stays unread until you turn it on for that familiar.
- `create_skill` saves a new skill with a name, description, and body, credited to the familiar and
  turned on for it alone. Familiars are told to save one after they solve a task they'd repeat.
- `update_skill` changes a skill the familiar made. It can't change yours or another familiar's.

A change reaches a familiar on its next turn, in the same chat. Skills never go into a familiar's
workspace or into `~/.claude` or `~/.codex`:

- **Claude** gets `--plugin-dir`, pointing at a folder Grimoire keeps for that familiar
  (`skill-plugins/<familiar id>` in the data folder) with a link to each skill it has on. Its
  process restarts and resumes the chat when the list changes.
- **Codex** familiars share one app server, so Grimoire gives it one extra skill folder
  (`skill-roots/codex`) with links to every skill some familiar has on, and each familiar's thread
  config turns off the ones that familiar doesn't have. A skill nobody has on is in neither.

The skills themselves live in `skills/<name>/` in the data folder. Deleting a skill deletes its
folder and turns it off everywhere. Grimoire doesn't run a skill's scripts itself; a familiar runs
them with its own access, like any other command.

## Spells and rituals

A spell is a list of steps, each sent to one familiar, which waits for the reply before the next.
In a step, `{{input}}` is the text you cast it with and `{{previous}}` is the last reply; the last
reply is added at the end when a step doesn't use it.

- **Steps that run together.** Tick "With step N" and a step starts at the same time as the one
  above it. The next step waits for all of them and gets every reply, each under its familiar's name.
- **Checks.** The loop button adds a check: if the reply contains, or doesn't contain, a phrase
  (case doesn't matter), the spell goes to the step you pick, like "doesn't contain APPROVED, go to
  step 2" to send a draft back to the writer. Otherwise it carries on. Each check sends the spell
  somewhere at most 3 times; a 4th match stops the cast with a message saying so.
- **History.** Every cast is saved with its starting text, start and end, and each step's familiar,
  the prompt as sent, and the reply. Each spell lists its last 5 casts. Click one to see every step,
  live while it runs, and "Cast again" with the same starting text. A cast cut short by quitting
  Grimoire shows as stopped.
- **Resume** continues a stopped or failed cast from its saved steps. Completed steps keep their
  replies, including steps that ran in parallel. If a step started without saving a result, check
  what it did before agreeing to run it again. Resume is unavailable for casts without a saved
  step list, changed steps, missing familiars, inconsistent history or exhausted loop limits.
  **Cast again** runs the entire spell from the beginning.

On the Spells page, steps that run together share an outline and a loop mark shows each check. On
Home, those steps link to the steps before and after them, and a check that sends work to a familiar
not already linked shows as a dashed line.

A ritual runs every few hours, daily at a time, or on chosen weekdays. It either sends a familiar a
message or casts a spell, with optional starting text. A ritual that casts a spell skips a run while
that spell is still going, and deleting the spell deletes its rituals. One timer sleeps until the
next run, and a run missed while Grimoire was closed fires once at the next launch.
The Mail trigger records a starting point without firing. Later checks collect up to 20 new inbox
messages at a time, oldest first. A larger burst continues on the next check.

`create_spell` takes the same options: `parallel: true` on a step, and
`check: { when: "contains" | "lacks", phrase, goToStep }` with steps counted from 1.

## Check-ins

Turn on "Check in on its own" in a familiar's settings, under Check-ins, and pick how often (every 15
minutes or more), the hours, and the days. Check-ins are off until you turn them on. The first one
runs at the start of the hours, then one every interval until the hours end. Hours that end before
they start run past midnight, and the same start and end means all day. The days are the days the
hours start on. Check-ins share the rituals' timer, saving never runs one, and a check-in missed while
Grimoire was closed runs once at the next launch if it's still within the hours.

Each check-in is one turn in a hidden chat, on a fresh session with the familiar's model. Grimoire
tells it the time, its ledger, its open questions in the inbox, the rituals that messaged it since the
last check-in (with what set them off), and its drafts from today. It replies with exactly NOTHING
when nothing needs you. Otherwise it acts only through Grimoire's tools: `ask_person` for a question
in the inbox, `draft_message` for a draft, `update_ledger`, and `remember`. Those show up the way they
always do, with notifications as Settings, Notifications says.

- A NOTHING reply leaves no row in any chat, no entry, and no notification, unless the check-in asked
  you something or made a draft first.
- Anything else stays as an entry under Check-ins in the familiar's settings, with a short summary
  and the transcript. The line under the switch says when the next one runs and how the last went.
- A check-in runs with workspace-only access even when the familiar has full access (Codex's
  `workspace-write` sandbox, Claude's `acceptEdits`), so an unattended run never gets an unsandboxed
  shell. Codex never asks for approvals there, so no command leaves its sandbox, which has no network
  and writes only to the workspace whatever your own Codex config says, and Claude gets no
  shell at all and no MCP servers from your own Claude settings. It can't use connectors, the vault,
  the browser, helpers, or other familiars; only the ledger, memory, inbox, drafts, `search_chats`,
  and `list_familiars` tools.
- It skips, with the reason under the switch, when the familiar is over its budget, when the plan
  limit guard is holding rituals back, when the familiar is in the middle of a turn in its chat or a
  room, or when its last
  check-in is still running. Each runs for at most 10 minutes. Familiars on another Mac can't check in
  yet, since Grimoire's tools don't reach them.

### Automatic reviews and skill suggestions

Turn on **Review chats automatically** in Memory or in the familiar's check-in settings.
It's off by default. Reviews use your selected model and count toward usage. They work for
local Claude and Codex familiars. After four new messages from you, starting a new chat or
leaving the chat idle for 15 minutes can trigger a review. A longer conversation also gets
reviewed after 20 turns. Reviews respect budgets and the plan limit guard.

The familiar looks back at a copy of the chat. Grimoire validates its proposed changes before
saving any. It can merge duplicate notes and update its own entries. It can't edit your
entries or overwrite a note that changed during review. If Grimoire can't copy the chat or
validate the reply, the messages stay eligible for another review.

When the familiar reports the same successful workflow on two different requests, it can
suggest a skill. A number on the memory button shows pending suggestions. Open one to read
the instructions. **Save skill** enables it for that familiar. **Dismiss** leaves the library
alone. A correction to an enabled skill the familiar wrote can prompt an update. Compare
the current and proposed instructions before approving. An update affects everyone who uses
the skill. A suggestion can't replace instructions that changed after the review.

## Familiars asking familiars

Familiars can talk to each other behind the scenes, out of both main chats:

- `ask_familiar` asks another familiar something and waits up to 10 minutes for the reply.
- `message_familiar` sends a message and carries on. When the other familiar is done, its reply
  arrives in the sender's chat as a new message labeled "Reply from Scribe", which starts the
  sender's next turn.

Each exchange runs in a side conversation: a hidden chat of the familiar being asked, with its own
CLI session. That session starts as a copy of the familiar's current chat (Claude's
`--fork-session`, Codex's `thread/fork`), so it answers from what it knows, and its main chat stays
as it was. It runs alongside whatever the familiar is doing for you. A familiar can follow up in the
same conversation by passing its id as `thread`.

The asking familiar's chat shows a row like "Asked Scribe" or "Messaged Scribe". Click it to read
the conversation in place, live while the other familiar works. Side conversations stay out of the
chat list, search, and backups.

Handoffs in the sidebar lists the latest 100 of these exchanges, newest first: who handed what to
whom, when, whether it's Waiting, Accepted, Done, or Failed, and a link that opens each thread.

`list_familiars` also lists the familiars on linked Macs, online or not. A familiar picks one by id,
by name when it's unique, or as "Scribe on NigelBot". The same limits apply across Macs, and the side
conversation lives on the familiar's home Mac, so the asking Mac's chat and Handoffs page name it
without opening it. If that computer is offline, the request fails at once.

Grimoire refuses a question or message when:

- a familiar asks itself;
- it would make a loop, like Scribe asking Researcher while Researcher waits on Scribe;
- it would be a fourth familiar in a row (A asks B, B asks C, C asks D is the limit);
- a familiar has already sent 5 messages with `message_familiar` in the last 10 minutes;
- Settings, Permissions says no. "Who can ask whom" is any familiar (the default), only familiars in
  the same coven, or nobody.

Turn on "Approve each question" in the same section and Grimoire asks you first: "Researcher wants to
ask Scribe" (or "wants to message"), with the message. No answer in 2 minutes counts as Deny.

Grimoire tells Codex (`tool_timeout_sec`) and Claude (the MCP server's `timeout`) to allow 15
minutes for its tool calls, since their defaults are shorter than a reply can take.

## Vault

Settings, Vault holds logins, API keys, cards, and passkeys. Secret values go in your macOS Keychain
under `dev.talix.grimoire.vault`; Grimoire's database stores only the name, site, username, and a
card's last four digits.

Familiars can find items with `vault_search` (no secrets) and use one with `vault_use`:

1. Grimoire asks you in the corner of the window: "Researcher wants to use the password for
   github.com". Allow once, Always allow, or Deny. No answer in 2 minutes counts as Deny.
2. On yes, Grimoire puts the secret in a one-time named pipe and gives the familiar only its path.
   The familiar reads it inside the command that needs it, like `curl -H "Authorization: Bearer
   $(cat <path>)"`, so the value never enters the conversation sent to OpenAI or Anthropic.
3. The pipe gives out the secret once, then disappears. Unread, it expires after 2 minutes.

A familiar with shell access could still print what it reads, so Grimoire tells familiars never to,
and every request shows in the item's history. An item's page lists the familiars you've always
allowed, with a button to make them ask again.

When the vault doesn't have what a familiar needs, it asks with `vault_request`. A card in the corner
of the window says which password or API key it wants and why. Type it in and press Save and use once:
the value goes to your Keychain, and the familiar gets a one-time path as above. Its next use asks you
again. To keep nothing, turn off Save to my vault and press Use once: the familiar gets the path, and
the value is gone once it's read or after 2 minutes. The card closes after 10 minutes, or press Not now. A notification, the Inbox, and the phone
app show the request, but only the card on your Mac takes the value.

### Passkeys

1. Open the familiar's Browser from its chat header and press Take over.
2. Sign in to the site and add a passkey in its security settings. Grimoire saves it in the vault and
   says so above the page.
3. Press Hand back. From then on the familiar can sign in with `browser_passkey`: Grimoire asks you
   like any other vault item, loads that one passkey, clicks the sign-in button, and takes the passkey
   out again.

The private key goes only from your Keychain to that browser. The familiar and the Vault page never get
it. Chromium offers a site only its own passkeys.

- macOS doesn't let apps read the passkeys in your Passwords app, so add a new one for each site. Most
  sites allow several.
- They work in your familiars' browsers, not in Safari or your own browser.
- A familiar can't add a passkey to your account. Only you can, while you have control.
- Adding another passkey for the same account replaces the one in the vault, as it does on a phone.
- Grimoire tells the site you were verified when you allow the sign-in. It doesn't ask for Touch ID.
- With two passkeys for one site, the familiar's request names the account.
- While you have control, only new passkeys and ones you've always allowed that familiar to use work. A
  page can sign in with a loaded passkey without a click, so the others wait for Hand back and a request.

## Mac apps

A familiar's settings have a Mac apps group with a switch for each app, all off at first. A familiar
only sees the tools for the apps it has on, and Grimoire refuses the rest. The tools appear in the
familiar's next new chat.

<p align="center">
  <img src="docs/screenshots/mac-apps.png" width="480" alt="The Mac apps group in a familiar's settings, with Calendar and Contacts turned on">
</p>

- **Calendar**: `calendar_events` lists events in a range of up to 92 days, at most 50 at a time.
  `calendar_create_event` adds one, and invites no one.
- **Reminders**: `reminders_list` lists up to 50, incomplete first by due date. `reminders_add` adds one.
- **Contacts**: `contacts_search` finds up to 10 people by name, email, or phone number, with their
  name, organization, and up to 3 emails and phone numbers each.
- **Mail**: `mail_search` matches the subject or sender in the inbox of every account, or in one
  mailbox, newest first, from the last 30 days unless the familiar gives dates. It returns 20 messages,
  or up to 50. `mail_read` returns one message's headers and up to 8,000 characters of plain text.
  Mail has to be open. Familiars can't send mail; they write replies with `draft_message`.
- **Shortcuts**: `shortcuts_list` lists your Shortcuts by name, and `shortcuts_run` runs one, with
  optional text input of up to 2,000 characters, and returns up to 4,000 characters of its text output.

Adding an event, adding a reminder, and running a Shortcut ask you first, in the corner of the window,
with a notification when approval notifications are on. The card shows the event, reminder, or
Shortcut and all of its input, and names the account when two calendars share a name. There's no "Always allow": a Shortcut can send messages or change settings,
so each run asks again. No answer in 2 minutes counts as Deny.

macOS asks for permission the first time a familiar uses Calendar, Reminders, or Contacts, and the
first time Grimoire controls Mail. If you said no, the familiar tells you where to allow it: System
Settings, Privacy & Security, then Calendars, Reminders, Contacts, or Automation. Calendar,
Reminders, and Contacts go through Apple's EventKit and Contacts frameworks, Mail through
JavaScript for Automation, and Shortcuts through the `shortcuts` command.

Mac apps run on this Mac, so familiars on another computer over SSH or on a linked Mac don't get them.
A familiar answering a question from a familiar on a linked Mac can't use them either, since its
reply goes to that Mac.

## Permissions

Settings, Permissions decides when familiars need your OK before a shell command:

- **Never ask** (the default): familiars act on their own, within the access you gave each one.
- **Ask when a rule matches**: Grimoire asks when a command matches an "Always ask" rule. It starts
  with `git push*`, `rm -rf *`, and `sudo *`, plus rules that catch a familiar sending messages
  itself (`*sendmail *`, `*osascript*Mail*`, `*hooks.slack.com*`, `*gh * comment*`).
- **Ask before every command**: Grimoire asks unless an "Allow without asking" rule matches. An
  "Always ask" rule wins when both match.

In a rule, `*` matches anything. "Always allow" on a prompt adds an allow rule for that exact
command. Codex asks through its approval requests (Grimoire sets its approval policy to
`untrusted`, so commands it knows only read run without asking); Claude asks through a `PreToolUse`
hook on Bash that Grimoire registers, which runs even for commands your own Claude settings allow.
Antigravity, Grok Build, OpenCode and Muse Code ask through the Agent Client Protocol. With workspace
access, they and Claude ask before every command in all three modes, unless an allow rule matches.

## Telegram

Settings, Channels connects a Telegram bot, so you can reach this Mac's familiars from Telegram
anywhere. It's off until you turn it on.

1. In Telegram, message @BotFather, send `/newbot`, and copy the token it gives you. You don't need
   a developer account.
2. Paste the token in Settings, Channels and turn on "Use Telegram". Grimoire checks the token with
   Telegram and keeps it in your Keychain.
3. Click "Show a pairing code" and send `/start CODE` to your bot, or click "open it in Telegram". A
   code is 8 characters, works once, lasts 10 minutes, and dies after 5 wrong tries.

After that the bot listens only to your account in your private chat with it. It ignores everyone
else, groups, channels, forwarded messages, and other bots. "Unpair" forgets your account, and
"Remove token" forgets the bot.

- `/familiars` shows a button for each familiar on this Mac. Tap one, then write to it. Your messages
  show "Via Telegram" in its chat, and its reply comes back to Telegram with its name in front,
  split into parts when it's longer than Telegram allows.
- A familiar's inbox questions arrive with a button for each option, and drafts arrive with "Mark
  sent" and "Discard". Only questions and drafts that open after you pair are sent.
- Approvals arrive as a notice, like "Warden needs your OK: git push. Open Grimoire to answer."
  Telegram can't answer them.
- Rituals that run and spells that end are sent when Settings, Notifications has "Rituals and spells"
  on, and approval notices when "Approvals" is on.

Grimoire asks Telegram for new messages over outbound HTTPS, holding each request open up to 50
seconds, and remembers where it stopped so a restart doesn't repeat anything. It sends the token
to curl on stdin, never on a command line. Telegram's servers can read everything in a bot chat,
so use the phone companion for anything you'd keep on your tailnet.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/telegram-pairing.png" alt="Settings, Channels showing a bot, a pairing code, and a link to open it in Telegram"></td>
    <td width="50%"><img src="docs/screenshots/telegram-paired.png" alt="Settings, Channels paired with a Telegram account, with messages going to the Researcher familiar"></td>
  </tr>
</table>

## Notifications and the menu bar

Grimoire sends a macOS notification when:

- a familiar finishes a turn ("Scribe finished", with the first line of the reply) or fails one,
- a familiar needs your OK ("Warden needs your OK", with the command or the vault item), with Allow
  and Deny buttons on the notification,
- a ritual runs ("Morning briefing ran"), or a spell ends ("Topic brief finished" or "Topic brief
  failed at step 2"). The steps inside a spell stay quiet.

Clicking a notification opens the main window on that familiar, where an approval card waits in the
corner. macOS asks for permission when the first notification is about to go out. Settings,
Notifications turns each kind off, and "Only while Grimoire is in the background" (on by default)
keeps them quiet while the main window is in front.

The menu bar shows Grimoire's seal with the number of familiars working beside it. Its menu lists
each familiar with its face (click one to open its chat), then Open Grimoire and Quit Grimoire. A
familiar that's working has a green dot and says Working, and one with a reply you haven't seen has a
blue dot and says New reply. Settings, General hides the menu bar item.

Notifications use `UNUserNotificationCenter`, which works only from a bundled `Grimoire.app`; under
`bunx tauri dev` they're off. The menu bar icon is drawn in `scripts/icons.mjs` as
`src/assets/tray.svg`; render it with `bunx @resvg/resvg-js-cli --fit-width 18` (and 36 for
`tray@2x.png`) into `src-tauri/icons/tray.png`.

## Background mode

Run Grimoire on a Mac mini or Mac Studio that stays on, and drive it from your laptop through
[linked Macs](#linked-macs) or your phone. Settings, General, Background has three switches, all off
by default:

- **Run in the background.** Closing the window hides it and the Dock icon, and Grimoire keeps
  running. Opening Grimoire again (Dock, Finder, `open -a Grimoire`), the menu bar's Open Grimoire, or
  a notification click brings the window back.
- **Start at login.** Writes `~/Library/LaunchAgents/dev.talix.grimoire.background.plist`, which runs
  `open -g -b dev.talix.grimoire --args --background` when you log in, so Grimoire starts with no window
  and no Dock icon. The menu bar item stays if it's on. Opening by bundle ID keeps it working after you
  move or rename the app. macOS loads it at the next login. Turning it off unloads it with
  `launchctl bootout` and deletes the file. It works only from Grimoire.app, not a development build.
- **Keep this Mac awake while Grimoire runs.** Runs `caffeinate -i -w <Grimoire's pid>`, which stops
  idle sleep and ends when Grimoire quits. The display can still sleep. If caffeinate stops, Settings
  restarts it, and says so if it can't.

You can also start it by hand with `open -a Grimoire --args --background`. Rituals, event triggers,
the phone companion, and linked Macs don't need the window. Background mode still needs a logged-in
macOS session; with no one logged in, nothing runs. Running Grimoire on a Linux server with no
display is planned separately.

## Usage

Settings, Usage shows your plan limits and what Grimoire itself used:

- **Codex**: the 5-hour and weekly limits from `account/rateLimits/read`. Opening the page starts
  `codex app-server` if it isn't running; it stops again after 10 idle minutes.
- **Claude** reports limits while it replies. After a reset, Grimoire waits for a new
  `rate_limit_event` before showing that limit again.
- **Gemini** shows the five-hour and weekly limits that Antigravity reports through
  `agy usage --json`. Google Gemini API keys in Cloud chat have separate usage.
- **Grimoire, last 7 days**: tokens per turn, input and output together, by source (you, rituals,
  spells) or by familiar, with a daily chart and a table of the numbers.

## Budgets

A familiar's settings can cap its tokens per day or per week, counted from the usage Grimoire records
for each turn. A day starts at local midnight and a week on Monday. Once a familiar has used its
budget, Grimoire refuses new turns with a message saying how much it used and when it starts again.
Its rituals skip and log why, and a spell stops at its step with the same error. Usage, By familiar,
shows each budget as a bar under the familiar.

The plan limit guard ("Pause rituals when a plan limit passes 90%", on by default) sits under the
plan limits in Usage. Before a ritual runs, Grimoire checks the familiar's provider: a fresh Codex
reading for Codex familiars, and Claude's latest snapshot for Claude familiars. When a window that
hasn't reset is past the percentage, the ritual skips. Home and Rituals show a short notice, and the
ritual's row says why it skipped. Your own messages, "Run now", and spells still run.

## Export and import

Export a familiar from its settings, a spell from its editor, a coven from "Edit", or one of your
themes from the theme editor. Each becomes one JSON file, like `Researcher.grimoire.json`, with a
`kind` and a `version`:

- A familiar carries its name, provider, model, effort, access, avatar, and budget, and the SSH
  destination of a familiar on another computer. Never its workspace folder, session, or chat.
- A spell names the familiar for each step, so it works on another Mac with familiars of those names.
- A coven carries its members' names. A theme is the same JSON as a file in the themes folder.

Settings, General, "Export a backup" saves familiars and covens with their memory, spells, rituals, your themes, skills
with the familiars that have each on, and settings (Claude billing, the dock, permission rules, and the plan limit guard) in one file. Chat
history goes in only when you tick "Include chat history". Vault items, Keychain secrets, and vault
grants never do.

"Import" takes a backup or any shared file and shows what it adds first. Everything gets a new id.
A name you already have gets " (2)". Spell steps, rituals, and coven members point at the familiars
the file brings, or else at yours with the same name; anything that can't be placed is listed and left
out. A skill comes in turned on only for the familiars the file brings; for one of yours with the same
name it comes in off. Imported familiars get new workspace folders under `~/Grimoire`, and the rows go in one
transaction. A familiar the file gives full access comes in with workspace access, unless you turn on
"Keep full access" in the preview.

### Grok Bot templates

"Import a Grok Bot template" on the summon form copies a template from the
[Grok Bot marketplace](https://x.ai/bot/marketplace). Paste a template page or a share link, like
`https://x.ai/bot/marketplace/bots/haggle-bot` or `https://x.ai/bot/pwQ612YrX3R0eACnIMlom`, or pick one
from Browse. The marketplace has no public API or export format. Grimoire reads the template data the
public pages carry for their own rendering, so import can stop working when x.ai changes those pages.
Private bots, and share links that aren't listed in the marketplace, can't be imported.

Grimoire has no persona field, so a template maps onto memory, skills, and rituals:

- The description, any instructions, and its memories become rules. Long text is split to fit
  memory's entry limit, and rows past the 16 KB limit start unchecked.
- Its skills become Grimoire skills, turned on for the new familiar only. The skill's title gives its
  name, its text the instructions, and "Use when asked to <title>" plus the first sentence the
  description.
- Its integrations become one fact naming the apps it expected. Grimoire connects none of them.
- Its routines become rituals. Templates describe schedules in words, so Grimoire guesses a daily or
  weekly time, and every ritual comes in turned off.

The preview shows what the template asks for, and you can edit or drop every rule, skill, and ritual
before anything is created. The text is someone else's, so the familiar gets workspace access and no tools
unless you turn on full access in the preview. The familiar is created through the same path as
"Import", in one transaction.

## Updates

Settings, Updates checks this repository's GitHub releases (the latest release's tag against the
app's version), once a day at launch unless you turn that off, or whenever you click "Check for
updates". A newer version shows in the sidebar and as a Download button that opens the release.
Installing it is a download for now; automatic installs need signed release builds.

## Themes

Pick a theme in Settings. The seven built-ins are named for old inks and pigments: Tyrian (the
default), Iron gall, Verdigris, Dragon's blood, Orpiment, Lapis, and Moonstone. Mode (system, light,
or dark) is a separate setting.

Your own themes are JSON files in `~/Library/Application Support/dev.talix.grimoire/themes`.
Settings opens the folder, and Grimoire reloads it whenever its window comes back to the front, so
any text editor works. "Make a copy to edit" opens the same file in the built-in editor.

```json
{
  "version": 1,
  "name": "Rainy library",
  "colors": { "accent": "#8fb3c9" },
  "variants": {
    "dark": { "canvas": "#14181c" },
    "light": { "canvas": "#f3f5f6", "accent": "#2f6d8f" }
  },
  "css": "[data-slot=\"sidebar\"] { border-right: 2px solid var(--accent); }"
}
```

- `colors` applies to both appearances, and `variants.dark` or `variants.light` override it. Each
  appearance needs `canvas` (the background) and `accent`; Grimoire derives the rest. A theme with
  only one appearance always shows in it.
- Optional roles: `sidebar`, `surface`, `raised`, `text`, `textMuted`, `textFaint`, `border`,
  `accentForeground`, `userBubble`, `success`, `warning`, `danger`, and `dangerSurface`, all in hex.
- `css` runs after Grimoire's own styles. Target the stable hooks, not class names: `[data-slot]` is
  set on `sidebar`, `sidebar-row`, `page`, `chat`, `chat-header`, `message` (with `data-role` of
  `user`, `assistant`, or `tools`), `composer`, and `dock`. `--font-ui` and `--font-display` set the
  two typefaces. Remote files don't load, because the app's content security policy blocks them.
  Approval cards sit in their own layer that theme CSS can't style or cover.
- A theme a familiar made never applies on its own. Clicking it in Settings shows a preview with
  Apply and Cancel, and a familiar's `set_theme` call can only switch to built-in or your own themes.
- A file that fails to load shows its error under the theme list.

## App icons

Grimoire has two icons, a red wax seal on paper and the same seal on dark ink. Settings switches
between them or matches the app's appearance. The Dock shows your choice while Grimoire is open;
Finder and a closed Dock icon show the paper one, which is the bundle icon.

The icons are drawn in `scripts/icons.mjs`. To change them:

```sh
bun scripts/icons.mjs     # writes src/assets/icon-paper.svg and icon-night.svg
bunx @resvg/resvg-js-cli --fit-width 1024 src/assets/icon-paper.svg app-icon.png
bunx @resvg/resvg-js-cli --fit-width 512 src/assets/icon-paper.svg src-tauri/icons/app-paper.png
bunx @resvg/resvg-js-cli --fit-width 512 src/assets/icon-night.svg src-tauri/icons/app-night.png
bunx tauri icon app-icon.png    # then delete the android and ios folders it adds
```

## How it works

<details>
<summary>Processes, sessions, storage, and the familiar tools</summary>

- **Processes.** Nothing starts at launch. Codex familiars share one `codex app-server` process
  (JSON-RPC over stdio), started on the first Codex message and stopped after 10 idle minutes. Each
  Claude familiar gets one `claude -p --input-format stream-json` process, started on its first
  message and stopped after 5 idle minutes. Closing Grimoire stops them all. A familiar on another
  computer runs the same command through `ssh -T`, and each remote Codex workspace gets its own app server.
- **Sessions.** Each chat saves its Codex thread ID or Claude session ID, so a restart resumes the
  same conversation. "New chat" starts a chat with no session; opening an older chat loads its
  session for the next turn. The current chat's session is also kept on the familiar, which is what
  the providers resume. Switching provider clears them all, and the first turn in each chat hands the new
  provider its latest messages.
- **Search.** Messages are indexed in an SQLite FTS5 table that triggers keep in sync as messages are
  added, streamed, and deleted. Tool and error rows aren't indexed.
- **Streaming.** Text goes to the window at most every 50 ms and to SQLite every 750 ms and at the
  end of each turn. Markdown renders once a message is finished.
- **Queue.** A message sent while a familiar works waits and runs next. Stop interrupts the turn
  (Claude through its interrupt request, Codex through `turn/interrupt`) and cancels the queue.
- **Familiar tools.** Grimoire gives each familiar an MCP server named `grimoire` (`--mcp-config`
  for Claude, thread config for Codex, the session's server list for the others) with `list_familiars`, `list_spells`, `create_spell`,
  `list_themes`, `create_theme`, `set_theme`, `vault_search`, `vault_use`,
  `vault_request`, `ask_familiar`, `read_memory`, `remember`, `forget_memory`, `search_chats`, `list_skills`, `create_skill`, and
  `update_skill`, plus the [Mac app](#mac-apps) tools a familiar has turned on. The CLI starts
  `grimoire mcp <socket> <agent-id>`, which asks the app for that familiar's tool list and relays
  calls to the app over `grimoire.sock` in its data folder (owner-only). Each server gets
  a random token for its familiar in `GRIMOIRE_TOOLS_TOKEN`, and the app refuses a call whose token
  doesn't match the familiar it names. Familiars can't cast, edit, or delete spells. `grimoire mcp`
  alone is a separate server for your own agents, with only the
  [phone tools](docs/phone-companion.md#pair-without-opening-the-mac). `grimoire mcp on` and
  `grimoire mcp off` are its switch, and turning it on takes the Mac's login password.
- **Claude billing.** With "Subscription" (the default), Grimoire removes
  `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, and `ANTHROPIC_BASE_URL` from the `claude` process
  so it uses your claude.ai Pro or Max sign-in. "API key" leaves them in place.
- **Storage.** `~/Library/Application Support/dev.talix.grimoire/grimoire.db`, with your themes in
  `themes/`, memories in `memory/`, skills in `skills/`, and attachments in `attachments/` beside it. Default workspaces go under `~/Grimoire`. Deleting a familiar keeps its
  workspace folder.
- **Names.** The code calls a familiar an agent, a spell a workflow, and a ritual a routine.

</details>

## Checks

```sh
bun run test                     # timeline, models, chat store, palette, moods, themes, spells, budgets, imports, skills
bun run build                    # typechecks the app and its tests, then builds dist/
cd src-tauri
cargo test                       # unit tests
cargo test -- --ignored          # live turns against the real codex and claude CLIs (costs tokens)
cargo clippy --all-targets -- -D warnings
```

GitHub Actions runs the frontend checks on Ubuntu and the Rust tests and clippy on macOS for each push
to main and each pull request. Pull requests that do not change Rust inputs skip the macOS job, and CI
skips the live CLI tests. `rust-toolchain.toml` pins the Rust version, so local clippy matches CI.

## License

[MIT](LICENSE)
