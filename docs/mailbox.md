# Gmail and Slack

Grimoire can read the Gmail and Slack accounts you connect in **Settings > Channels**. They feed
the daily brief, read tools for familiars you choose, and rituals that run on new unread mail or
Slack mentions. All three use the same connection and the same access. Nothing here can send,
change, or delete anything in either service.

## What each connection allows

- **Gmail** signs in through your own Google Desktop OAuth client with the `gmail.metadata` scope.
  It reads labels, headers, and mailbox history. It can't read message bodies or attachments, and
  Gmail refuses its search queries, so filters run on headers in Grimoire.
- For **Slack**, create a user token with only `search:read`. Search can include direct messages and private channels you can access. Grimoire calls `auth.test` and
  `search.messages`, so it finds what you could find with Slack's search box.

Turning a familiar's tools on or off, or saving a ritual, never changes these grants. To change
access, disconnect and connect again in Settings > Channels, or revoke the app at Google or Slack.

## Familiar tools

Gmail and Slack start off. Connect them in **Settings > Channels** on the familiar's home Mac.
Any linked Mac can then turn either on under **Gmail and Slack** during Summon or in the
familiar's settings. The switches show the home Mac's accounts. Sign-in credentials stay there.
A different account needs its own grant.

- `gmail_unread` lists unread messages in a label, Inbox by default. It shows the latest subject, sender,
  date, and a link. Optional `from` and `subject` filters look through the newest 25 unread.
- `slack_mentions` lists recent messages that mention you, including the sender, channel, time, text and a link.
- `slack_search` runs a Slack search query, like `launch in:#team-ops from:@ana`, and returns the
  same fields.

Each tool returns at most 20 items, 10 by default. The tools run on the familiar's home Mac.
They are off in check-ins and helpers, and in side conversations that a familiar on a linked Mac
started, because those replies go to the other Mac.

To reply, a familiar uses `draft_message`. The draft waits in Drafts until you send it yourself.

## Rituals

On the Rituals page, choose **Gmail** or **Slack** under **Runs**.

- **Gmail** runs when new unread mail reaches a label, Inbox by default. You can limit it to senders
  whose name or address contains some text. Grimoire reads Gmail's history since the last check,
  so a burst of old unread mail never runs it.
- **Slack** runs when someone mentions you, anywhere or in one channel.

Grimoire checks both every 2 minutes. Like other event rituals, the first check only records where
things are, and a ritual runs at most once a minute. Gmail checks up to 100 history records per poll, applies the sender filter, and shows up to 10 matches. The next poll picks up where it left off. Slack checks the latest 20 mentions. A mention that Slack indexes late can fall behind a newer one. If Gmail has dropped the saved position
after about a week, or you connect a different account, the next check starts over without running.

A ritual passes along headers or Slack text to its familiar even when that familiar's read tools
are off. The ritual can use the tools you already granted to the familiar. Use a dedicated familiar with read-only access for incoming messages.

## Untrusted text

Subjects, sender names, and Slack messages come from other people. Grimoire flattens them to single
lines and puts them in a labeled block that tells the familiar to treat the contents as untrusted data. Text inside the block can't close it early. Links are kept only when they point to
`https://mail.google.com` or a `slack.com` workspace.
