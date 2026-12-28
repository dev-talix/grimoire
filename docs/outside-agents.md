# Outside agents

Let apps outside Grimoire, such as Grok Bot or Claude Code, message your familiars and read their
replies. Grimoire runs an MCP server for them on your Mac. Each app signs in once with a code you make,
and the code sets what the app may do. It's off by default.

## Connect Grok Bot

Grok Bot runs in the cloud, so it needs a public address for your Mac. Grimoire gets one from
[Tailscale Funnel](https://tailscale.com/kb/1223/funnel), which is part of the Tailscale app.

1. On the Mac, open **Settings > Outside agents**. Turn on **Let outside agents in**, then
   **Public address**. If Funnel is off for your tailnet, Grimoire shows Tailscale's link for turning it
   on and tries again every minute.
2. Pick what Grok Bot may do, then choose **Connect Grok Bot**. Grimoire copies a setup message, opens
   Grok Bot with the message in the box, and shows an approval code.
3. Send the message. Open the sign-in link Grok Bot gives you. Check that the page names your Mac
   and that you recognize where the browser will go after sign-in. Enter the code on that page.
   Never send the code in a chat.
4. Ask Grok Bot something like "ask Scribe what's left on the launch post".

Grimoire shows the name and return address the app supplied. In our Grok Bot test, **Connected apps**
listed **Cursor** with `www.cursor.com`. The name alone doesn't verify who requested access.

## Connect another app

Any app that takes a remote MCP server with OAuth works. Copy the address from **Other apps**. An app
on the same Mac doesn't need the public address. For Claude Code:

```sh
claude mcp add --transport http --scope user grimoire http://127.0.0.1:47622/mcp
claude mcp login grimoire
```

## What an app may do

| Level | Reads | Messages |
|---|---|---|
| Read | Familiars and their current chats with you | None |
| Message | The same | Familiars with workspace access |
| Full | The same | Every familiar |

A familiar with full access can run commands without asking you, so an app at the Full level can have
it do that. At every level, commands and files a familiar has to ask about wait for you on the Mac. To
approve each message too, turn on **Settings > Permissions > Approve each question**.

| Tool | What it does |
|---|---|
| `list_familiars` | Lists the familiars on this Mac and which ones the app may message |
| `read_chat` | Reads up to 50 of the latest messages in a familiar's current chat |
| `send_message` | Messages a familiar and returns a conversation id right away |
| `wait_for_reply` | Waits up to 50 seconds for the reply. If this conversation needs your approval, the app gets a notice without the question itself. The app can call again if the familiar needs longer |
| `stop_reply` | Stops a familiar's work on the app's last message |

- Messages run in side conversations, apart from your own chats. You can read them all under **Handoffs**.
- The familiar is told that an app wrote, not you, and that its reply leaves the Mac.
- A familiar can't ask or message another familiar from an app's conversation, since the other one may
  have more access than the app was given.
- An app only sees conversations it started. It can have 3 messages running at once and send 30 in 10
  minutes.
- Familiars on linked Macs aren't listed. Turn this on at their own Mac.

## Security

- **Approval codes** are 8 characters, work once, last 10 minutes and die after 100 wrong tries. Someone who
  finds your public address could use up those tries. They can't get in that way, but you'd need a new code.
- **Sign-ins** last 30 days. **Remove** ends one right away and stops what the app has running, and so does
  turning off **Let outside agents in**. Grimoire keeps only a SHA-256 hash of each token.
- **The server** listens on `127.0.0.1:47622` for apps on this Mac. The public address leads to a port of its
  own, `127.0.0.1:47623`, so a request from the internet can't pass for a local one.
- **The public address** is `https://<your Mac>.<tailnet>.ts.net`, with `:8443` or `:10000` when the
  earlier ports are in use. Grimoire never takes a port something else uses with `tailscale serve`,
  because Funnel would make it public. Anyone can open the sign-in page. Nobody gets further without a
  code. Turning the switch off closes the address. If you close it in Tailscale while Grimoire is
  running, Settings detects the change within a minute. Turn **Public address** off and back on to reopen it.
- **What an app reads** goes to that app and the company that runs it.

Quitting Grimoire closes the public address. If the switch stays on, Grimoire opens it again at launch.
After a crash or a failed shutdown, check Tailscale Funnel. Its route can stay open and forward traffic
to anything that starts listening on local port 47623.
