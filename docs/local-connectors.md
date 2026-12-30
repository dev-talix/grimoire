# Local connectors

A local connector is an MCP server you already installed on this Mac. A familiar's Claude or Codex starts it over stdio. Grimoire has presets for Convex, shadcn/ui and Mailgun, and takes any other server you installed yourself.

Hosted connectors, like Linear or Notion, are a separate feature. Once you sign in on the home Mac,
you can turn them on for a familiar from any linked Mac.

## What Grimoire does and doesn't do

- You give the full path to an installed executable and its arguments, one per line. Grimoire doesn't search your PATH or install, download or update anything.
- Grimoire never starts a server itself. Opening the settings page or adding a server only checks that the file exists and is executable. The familiar's CLI starts the server when a chat needs it.
- Grimoire passes the path and arguments directly to the CLI. It refuses `${...}`, `$(...)` and backticks in arguments, and it refuses shells and package runners as the executable, such as `sh`, `bash`, `zsh`, `env`, `npx`, `npm`, `pnpm`, `yarn`, `bun`, `bunx`, `deno`, `uv`, `uvx` and `pipx`. It also checks the file a symlink points to. Interpreters like `node` or `python3` work with a script path, but not with `-e`, `-c` or `--eval`.
- Credentials stay out of Grimoire. A server signs in through its own CLI, like `npx convex login`, or reads environment variables that you name. Grimoire stores only the names. It refuses arguments that look like keys or tokens, because any app on the Mac can read a process's arguments.
- Grimoire refuses `--dangerously-...` flags, so Convex keeps production deployments off.

## Who gets a server

Check each of these requirements before using a server.

- You turned it on for that familiar, under Familiars on the server's row.
- The familiar uses Claude or Codex and runs on the Mac where you installed the server. Configure local servers on that Mac. SSH familiars can't use them.
- The turn is in the familiar's main chat. Side conversations, helpers, check-ins and memory reviews run without local servers.
- The executable still checks out and every named variable is set in Grimoire's environment. When one isn't, the server is left out of that turn, and Grimoire logs only the server's name and the reason.

Once you turn a server on for a familiar, the familiar can call its tools without asking each time, the same as a hosted connector. Shell commands still go through Grimoire's permission rules, and the familiar's access level and sandbox don't change. The MCP server itself runs outside the CLI's command sandbox with your user's permissions, like any program you start. Only turn on servers you trust, for familiars that need them.

A turn started by a phone, Telegram or a ritual can use the same tools in the main chat. With Mailgun, a key with send access allows the familiar to send mail without a separate draft confirmation. Use read-only credentials wherever possible.

A change takes effect on the familiar's next turn. Claude restarts its process and resumes the chat. Codex reopens the chat's thread with the new servers.

## Environment variables

Grimoire passes named variables from its own environment to the server.

- Claude gets `"env": { "NAME": "${NAME}" }` in its MCP config, which it fills in when it starts the server.
- Codex gets `env_vars = ["NAME"]`, which it passes on from its environment.

Neither config file holds a value. Grimoire launched from the Dock or Finder doesn't see variables exported in `.zshrc`. Quit Grimoire, then run `/Applications/Grimoire.app/Contents/MacOS/grimoire` in a Terminal where the variable is already exported. The server's row says which names are missing. It never shows a value.

Grimoire refuses names that change how programs start, such as `PATH`, `HOME`, `NODE_OPTIONS`, and anything starting `DYLD_`, `LD_`, `ANTHROPIC_`, `CLAUDE`, `OPENAI_`, `CODEX_` or `GRIMOIRE_`.

## Convex

[Convex MCP server docs](https://docs.convex.dev/ai/convex-mcp-server) and [CLI reference](https://docs.convex.dev/cli/reference/mcp).

1. Install the Convex CLI in your project (`npm install convex`) or globally. Grimoire doesn't run `npx convex@latest`, which would download it.
2. Run `npx convex login` in Terminal to sign in. The MCP server uses that sign-in and the project's `.env.local`.
3. In Grimoire, choose Convex. For the executable, use `/path/to/project/node_modules/.bin/convex` or the global `convex`. The arguments are `mcp` and `start`.
4. To keep it to one project, add `--project-dir` and the project's absolute path on separate lines.

Convex can't reach production deployments by default, and Grimoire refuses `--dangerously-enable-production-deployments`.

## shadcn/ui

[shadcn/ui MCP server docs](https://ui.shadcn.com/docs/mcp).

1. Install the shadcn CLI in your project (`npm install -D shadcn`) or globally. Grimoire doesn't run `npx shadcn@latest`.
2. In Grimoire, choose shadcn/ui. For the executable, use `/path/to/project/node_modules/.bin/shadcn`. The argument is `mcp`.
3. Private registries go in the project's `components.json`, and their tokens go in the project's `.env.local`, as the shadcn docs describe. Grimoire never reads that file. Claude starts the server in the familiar's workspace, and Grimoire sets Codex's `cwd` to it, so the server finds the project's files. Point the familiar's workspace at the project.

## Mailgun

[Mailgun MCP server docs](https://documentation.mailgun.com/docs/mailgun/mcp) and [source](https://github.com/mailgun/mailgun-mcp-server).

1. Install the server with `npm install -g @mailgun/mcp-server`. It adds the `mailgun-mcp-server` executable to your npm bin folder. `npm prefix -g` shows that folder's parent.
2. Make a Mailgun API key limited to what the familiar needs. Make `MAILGUN_API_KEY` visible to Grimoire, as described above. For an EU account, also set `MAILGUN_API_REGION=eu` and add its name.
3. In Grimoire, choose Mailgun and pick the `mailgun-mcp-server` executable. There are no arguments. The variable name `MAILGUN_API_KEY` is filled in.

The Mailgun server can send email and change routes and webhooks. Turn it on only for familiars that should do that.

## Your own server

Choose "Your own server", give the executable's full path, and list its arguments one per line. For a script, give the interpreter's full path, then the script's path as the first argument. For example, `/opt/homebrew/bin/node` and then `/Users/you/servers/billing/index.js`. Name any variables it reads.

## Where it's kept

The list lives in Grimoire's settings table under `local_connectors`, as JSON. It holds names, paths, arguments, variable names and familiar ids. It holds no values. Backups and exports leave it out, because paths differ between Macs. Claude's MCP config file, in Grimoire's app data folder and readable only by you, holds the same command, arguments and `${NAME}` references.

## For developers

- `src-tauri/src/local_connectors.rs` keeps the list, checks setups, and builds the Claude and Codex server entries. Its tests use fixture files in a temp folder and never run them.
- `providers/claude.rs` and `providers/codex.rs` add `local_connectors::for_turn(agent, main_chat)` next to the hosted connectors. They include `local_connectors::signature(agent)` in the config key and thread signature, so a change reaches the next turn.
- `src/LocalConnectors.tsx` is the settings UI, and `src/localServers.ts` holds its types and helpers.
