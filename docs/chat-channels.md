# Chat channels

## Discord and WhatsApp

Grimoire can send a message to a Discord channel or a WhatsApp contact that you add in **Settings > Channels**. Every message waits until you read its exact text and destination and confirm it. Familiars can prepare a message with the `prepare_chat_message` tool, but they can't send one. Grimoire never reads Discord or WhatsApp and opens no port for either.

### How a send works

1. You write a message under **Discord and WhatsApp**, or a familiar prepares one for a destination you added. Either way it shows under **Waiting for you**.
2. The card shows where it goes and the exact text. You can edit or discard it.
3. Choose a send option. A separate confirmation card shows the destination and full message. Check both, then confirm or cancel.
4. The window sends back the destination and text it showed. If either changed since then, Grimoire refuses and asks you to read it again. A second click can’t submit a message that is still sending or already marked sent. If the connection drops or Grimoire closes during a send, check whether the message arrived before trying again.

The familiar that prepared a message hears whether you sent, opened, or discarded it, along with any edits you made.

### Discord

Create an incoming webhook in your Discord server.

1. Open the channel's settings, then **Integrations > Webhooks**. You need the Manage Webhooks permission.
2. Make a webhook, use **Copy Webhook URL**, and paste the URL under **Discord and WhatsApp**.
3. Grimoire checks the webhook with Discord's [Get Webhook with Token](https://docs.discord.com/developers/resources/webhook) call. It keeps the webhook id in its settings and the token in your Keychain. Each send goes to `https://discord.com/api/v10/webhooks/<id>/<token>?wait=true`, a URL that Grimoire builds itself.

- Messages appear under the webhook's name.
- `allowed_mentions` is empty, so `@everyone`, roles, and user mentions never ping anyone.
- A message can be up to 2,000 characters.
- A webhook posts to one channel. Grimoire doesn't send direct messages or read replies. Reading would need a bot connected to Discord's Gateway, which Grimoire doesn't run.

### WhatsApp

Add a contact's name and full international number. Choose how to send each message.

- **Open in WhatsApp.** Grimoire opens a [click to chat](https://faq.whatsapp.com/5913398998672934) link, `https://wa.me/<number>?text=<message>`. WhatsApp opens with the message filled in, and you press send from your own account. This needs no other setup.
- **Cloud API (optional).** Grimoire sends from a WhatsApp Business number through Meta's [Cloud API](https://developers.facebook.com/documentation/business-messaging/whatsapp/messages/send-messages) at `POST https://graph.facebook.com/v26.0/<phone-number-id>/messages`. To set it up, make an app in Meta's developer dashboard, add WhatsApp, and paste the phone number ID and an access token from **WhatsApp > API Setup**. Grimoire checks them with Meta and keeps the token in your Keychain.

#### Cloud API limits

- The business number can't be a number that you use in the regular WhatsApp app.
- Meta's test number only reaches recipients that you add in the dashboard. Temporary access tokens expire after 24 hours.
- WhatsApp accepts free-form text only within 24 hours of the contact's last message to the business number. Outside that window it requires an approved template, which Grimoire doesn't send.
- Meta reports incoming messages and later delivery failures only to a public HTTPS webhook. Grimoire keeps this Mac private and runs no such webhook. **Sent** means Meta accepted the message. Delivery can still fail.
- A message can be up to 4,096 characters. Link previews are off.

### What Grimoire stores

The settings database holds destination names, Discord webhook ids, WhatsApp numbers, the Cloud API phone number ID, and the 20 most recent sent or discarded messages. Webhook tokens and the access token are kept only in the Keychain. Removing a destination deletes its token and discards the messages waiting for it.
