# Integrations

Search **Settings > Connectors** for the service you want. The catalog lists 81 hosted MCP servers. Use **Add by URL** for a private HTTPS endpoint you trust, or **Local servers** to use a program that's already installed on this Mac.

Search also finds apps available through Channels, Mac apps and Skills. Each result tells you where to set it up. An entry in search says nothing about whether you've signed in or granted a familiar access.

## How a connector signs in

The catalog is `CATALOG` in `src-tauri/src/connectors.rs`. Adding an entry stores only its name and URL. Nothing is connected until the person signs in.

- **Browser sign-in.** Grimoire reads the server's OAuth metadata. It registers itself through dynamic client registration (RFC 7591), or it checks for a Client ID Metadata Document. The document must be published before a service that relies on it can sign you in. The browser handles account sign-in.
- **Pasted token.** Entries with `token_help` don't let apps register themselves. The person pastes a token instead, and Grimoire sends it as a bearer header. GitHub, Render and X work this way.

Grimoire refuses a server that doesn't ask for a sign-in, a URL with a login in it, and a sign-in server that isn't https. Catalog URLs carry no query strings, so no key ends up in the database or in logs. Tokens stay in the Keychain. Grimoire adds them to each request itself, so familiars never see them.

A connector does nothing for a familiar until the person turns it on in that familiar's settings. The app checks that choice on every call, using the familiar's socket token rather than anything the relay claims. Connectors run through this Mac, so familiars on linked Macs can't use them yet.

## Catalog

The catalog has 81 servers. The table lists the 36 added in December 2026, each with the setup page that names its URL. On 2026-12-12, the catalog check recognized a sign-in method for all 36. This checks public metadata or a configured token option. It does not test account access.

| Connector | Server URL | Sign-in | Setup guide and notes |
|---|---|---|---|
| Resend | `https://mcp.resend.com/mcp` | Browser | [resend.com/docs/mcp-server](https://resend.com/docs/mcp-server) |
| RevenueCat | `https://mcp.revenuecat.ai/mcp` | Browser | [revenuecat.com/docs/tools/mcp/setup](https://www.revenuecat.com/docs/tools/mcp/setup) |
| Mobbin | `https://api.mobbin.com/mcp` | Browser | [mobbin.com/mcp](https://mobbin.com/mcp). Its sign-in server is hosted on Supabase. |
| Firecrawl | `https://mcp.firecrawl.dev/v2/mcp-oauth` | Browser | [Firecrawl OAuth guide](https://docs.firecrawl.dev/developer-guides/mcp-setup-guides/oauth). The `/v2/mcp` address uses an API key instead. |
| X | `https://api.x.com/mcp` | Token | [docs.x.com/tools/mcp](https://docs.x.com/tools/mcp). Browser sign-in needs an app you register with X, so Grimoire takes the app-only bearer token. That token reads public data only. |
| Honeycomb | `https://mcp.honeycomb.io/mcp` | Browser | [Configuration guide](https://docs.honeycomb.io/integrations/mcp/configuration-guide). The team needs Honeycomb Intelligence turned on. EU teams add `https://mcp.eu1.honeycomb.io/mcp` by URL. |
| Buildkite | `https://mcp.buildkite.com/mcp` | Browser | [Remote MCP server](https://buildkite.com/docs/apis/mcp-server/remote/configuring-ai-tools) |
| Prisma | `https://mcp.prisma.io/mcp` | Browser | [prisma.io/docs/ai/tools/mcp-server](https://www.prisma.io/docs/ai/tools/mcp-server) |
| PlanetScale | `https://mcp.pscale.dev/mcp/planetscale` | Browser | [planetscale.com/docs/connect/mcp](https://planetscale.com/docs/connect/mcp) |
| Sanity | `https://mcp.sanity.io` | Browser | [sanity.io/docs/ai/mcp-server](https://www.sanity.io/docs/ai/mcp-server) |
| Jam | `https://mcp.jam.dev/mcp` | Browser | [jam.dev/docs/jam-mcp](https://jam.dev/docs/jam-mcp) |
| Axiom | `https://mcp.axiom.co/mcp` | Browser | [Axiom MCP server](https://axiom.co/docs/console/intelligence/mcp-server). EU: `https://mcp.eu.axiom.co/mcp`. |
| Postman | `https://mcp.postman.com/mcp` | Browser | [Remote server](https://learning.postman.com/docs/developer/postman-api/postman-mcp-server/postman-mcp-remote-server). The EU server takes API keys only. |
| Ramp | `https://mcp.ramp.com/mcp` | Browser | [agents.ramp.com/docs/mcp/setup](https://agents.ramp.com/docs/mcp/setup) |
| Mercury | `https://mcp.mercury.com/mcp` | Browser | [Connecting Mercury MCP](https://docs.mercury.com/docs/connecting-mercury-mcp) |
| Shortcut | `https://mcp.shortcut.com/mcp` | Browser | [Shortcut MCP server](https://www.shortcut.com/help/integrations/mcp-server/) |
| Socket | `https://mcp.socket.dev/` | Browser | [Remote Socket MCP](https://docs.socket.dev/docs/remote-socket-mcp) |
| LaunchDarkly | `https://mcp.launchdarkly.com/mcp` | Browser | [Hosted MCP server](https://launchdarkly.com/docs/home/getting-started/mcp-hosted). Not offered in federal environments. |
| incident.io | `https://mcp.incident.io/mcp` | Browser | [docs.incident.io/ai/remote-mcp](https://docs.incident.io/ai/remote-mcp) |
| Heroku | `https://mcp.heroku.com/mcp` | Browser | [Heroku Remote MCP Server](https://devcenter.heroku.com/articles/heroku-remote-mcp-server) |
| ClickHouse Cloud | `https://mcp.clickhouse.cloud/mcp` | Browser | [Remote MCP](https://clickhouse.com/docs/products/cloud/features/ai-ml/remote-mcp). Turn on the remote MCP server first, as the guide shows. |
| MotherDuck | `https://api.motherduck.com/mcp` | Browser | [MotherDuck MCP server](https://motherduck.com/docs/sql-reference/mcp/) |
| Hex | `https://app.hex.tech/mcp` | Browser | [learn.hex.tech](https://learn.hex.tech/docs/administration/mcp-server). Single-tenant and EU workspaces add their own Hex domain by URL. |
| Contentful | `https://mcp.contentful.com/mcp` | Browser | [Contentful MCP server](https://www.contentful.com/developers/docs/tools/mcp-server/). Each space needs the Contentful MCP app. EU: `https://mcp.eu.contentful.com/mcp`. |
| Help Scout | `https://mcp.helpscout.net/mcp` | Browser | [Help Scout article 1779](https://docs.helpscout.com/article/1779-connect-your-ai-agent-with-help-scout-to-search-conversations-and-pull-reports) |
| Polar | `https://mcp.polar.sh/mcp/polar-mcp` | Browser | [polar.sh/docs/integrate/mcp](https://polar.sh/docs/integrate/mcp). The sandbox server is `https://mcp.polar.sh/mcp/polar-sandbox`. |
| WorkOS | `https://mcp.workos.com/mcp` | Browser | [workos.com/docs/mcp](https://workos.com/docs/mcp) |
| Vanta | `https://mcp.vanta.com/mcp` | Browser | [developer.vanta.com](https://developer.vanta.com/docs/vanta-mcp). EU: `https://mcp.eu.vanta.com/mcp`. Australia: `https://mcp.aus.vanta.com/mcp`. |
| Lucid | `https://mcp.lucid.app/mcp` | Browser | [Lucid help center](https://help.lucid.co/hc/en-us/articles/42578801807508-Integrate-Lucid-with-AI-tools-using-the-Lucid-MCP-server) |
| New Relic | `https://mcp.newrelic.com/mcp/` | Browser | [New Relic MCP setup](https://docs.newrelic.com/docs/agentic-ai/mcp/setup). EU: `https://mcp.eu.newrelic.com/mcp/`. |
| Bitly | `https://api-ssl.bitly.com/v4/mcp` | Browser | [dev.bitly.com/bitly-mcp](https://dev.bitly.com/bitly-mcp/) |
| Jotform | `https://mcp.jotform.com` | Browser | [jotform.com/developers/mcp](https://www.jotform.com/developers/mcp/) |
| Apollo.io | `https://mcp.apollo.io/mcp` | Browser | [docs.apollo.io](https://docs.apollo.io/docs/apollo-mcp) |
| Customer.io | `https://mcp.customer.io/mcp` | Browser | [Get started](https://docs.customer.io/ai/mcp/get-started/) |
| Mux | `https://mcp.mux.com` | Browser | [mux.com/docs/integrations/mcp-server](https://www.mux.com/docs/integrations/mcp-server) |
| Rootly | `https://mcp.rootly.com/mcp` | Browser | [docs.rootly.com](https://docs.rootly.com/integrations/mcp-server) |

The other 45 are Linear, Notion, Sentry, GitHub, Atlassian, Figma, Stripe, Vercel, Supabase, Cloudflare, Airtable, ClickUp, monday.com, Intercom, Canva, Webflow, PayPal, Zapier, Todoist, Miro, Calendly, Cal.com, Dropbox, Coda, Gamma, Granola, Fireflies.ai, Attio, Close, Mailchimp, Klaviyo, Square, Wix, Dovetail, GitLab, Netlify, Neon, Railway, DigitalOcean, Render, PostHog, Amplitude, Mixpanel, Make and Apify.

A familiar can use every tool a server offers, including tools that write. Resend can send email, and Stripe, PayPal, Ramp and Mercury touch money. Turn those on only for familiars that need them.

## Other ways to connect

| Service | Where to set it up | What it does |
|---|---|---|
| Convex, shadcn/ui, Mailgun | [Local servers](local-connectors.md) | Run your installed CLI with the tools you grant to a familiar. |
| Gmail, Slack | [Channels](mailbox.md) | Read headers or messages, prepare a daily brief, or run a ritual. |
| Discord, WhatsApp | [Channels](chat-channels.md) | Review outgoing messages on this Mac. |
| Telegram | Channels | Chat with a familiar through your bot. |
| Google Calendar, Outlook | Mac apps | Add the account to Calendar or Mail, then turn on the app in a familiar's settings. |
| Contacts, Reminders, Shortcuts | Mac apps | Turn each app on for the familiar that needs it. |
| Tailscale | Linked Macs or Phone | Connect devices. Grimoire has no tools to manage the network. |
| Reusable instructions | Skills | Import a trusted SKILL.md file. |

Teams, Messages and Location have no built-in connector. For private services, use your own trusted MCP endpoint or installed server. Keep credentials out of URLs and arguments.

## Checked and left out

These services need a different sign-in flow or client.

- **Asana** (`https://mcp.asana.com/v2/mcp`) doesn't support dynamic client registration. Each client must be registered in Asana's developer console ([docs](https://developers.asana.com/docs/connecting-mcp-clients-to-asanas-v2-server)).
- **HubSpot, Box, Smartsheet, Pipedrive, Front, DocuSign, Zoom and Slack's own MCP server** published sign-in metadata with no registration endpoint when probed on 2026-12-12.
- **Hugging Face, Context7, Exa and Clerk** accept a session without a sign-in. Grimoire only connects servers that ask for one.
- **Ahrefs** forbids custom JSON-RPC clients on its MCP endpoint ([docs](https://docs.ahrefs.com/mcp/docs/introduction)), and Grimoire relays JSON-RPC itself.
- **Plaid** documents its Dashboard server at `https://api.dashboard.plaid.com/mcp` with a client-credentials token, not a browser sign-in ([docs](https://plaid.com/docs/resources/mcp/)).

Any of these can still be tried with Add by URL if the service changes.

## Checking the catalog

- `cargo test --lib connectors` checks that every entry has a unique id, a safe URL with no query string, and an https setup guide.
- `bun test --conditions=browser src/connectors.test.ts` covers search, template suggestions and the services listed elsewhere in Grimoire.
- `cargo test --lib catalog_servers_offer_sign_in -- --ignored --nocapture` asks every catalog server for its sign-in metadata. It sends an initialize with no token and reads public metadata. It never registers or signs in. Some servers sit behind bot protection and can fail from some networks. On 2026-12-12 Gamma answered with a Cloudflare challenge page.
