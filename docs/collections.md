# Marketplace

Open Tools > Marketplace to start a familiar from a template. You can choose from three sources.

- **Bundled.** Twelve templates ship with Grimoire in `src-tauri/src/collections/templates.json`, such as Inbox Triage, Meeting Prep, Code Reviewer, and Weekly Planner.
- **Proposed in chat.** A familiar calls the `propose_familiar` tool after talking through what you want. The proposal waits in Marketplace until you review it.
- **A shared file.** Someone exports one familiar as a `.familiar.json` file and sends it to you.

Each source opens the same review sheet. You can edit the name, instructions, skills, rituals, connectors, and example prompts, and untick anything. Nothing is created until you press Create familiar.

## What a template holds

| Field | Becomes |
| --- | --- |
| `instructions` | Memory rules the familiar reads at the start of every chat |
| `skills` | Skills turned on for the new familiar only |
| `rituals` | Rituals, always turned off, with a daily or repeating schedule only |
| `connectors` | Connector catalog ids. Ticked ones are added and turned on for the familiar. You still sign in yourself |
| `examples` | Prompts shown after the familiar is created |

Installing goes through the same planner as Settings > Import (`exports::plan` and `exports::apply`). That keeps the checks the same: unique names, valid skills, and an all-or-nothing write. Full access is off unless you turn it on in the review. A template can't ask for full access.

## Sharing a familiar

Share as a file builds a template from one familiar on this Mac:

- its memory **rules**. Facts and project notes stay behind, because they're about you.
- the `SKILL.md` of each skill it has on. Other files in a skill folder stay behind.
- its clock rituals. Event rituals stay behind: webhooks, file watches, GitHub PRs, and mail.
- its connectors that come from the catalog, by id. Custom connector URLs, sign-ins, and tokens stay behind.

The file never carries chat, the workspace path, the session, vault items, or grants. Before saving, Grimoire scans every text field. Anything that looks like a password, API key, token, or private key blocks the save. Email addresses and `/Users/...` paths show as warnings for you to check.

File format:

```json
{ "kind": "grimoire-familiar", "version": 1, "template": { "name": "...", "instructions": ["..."], "skills": [], "rituals": [], "connectors": [], "examples": [] } }
```

Importing checks the file again. Files over 1 MB are refused. Unknown connector ids and invalid avatars are dropped with a note. Event rituals, bad skill names, and oversized text are refused.

## The `propose_familiar` tool

Only a familiar's main chat on this Mac gets the tool. Side conversations and familiars on other Macs don't. A proposal that looks like it holds a secret is refused. Each familiar can leave up to 10 pending proposals and revise its own with `replaces`. Proposals are deleted with the familiar that made them.

## Storage

`collections::init` creates two tables with `CREATE TABLE IF NOT EXISTS` and doesn't bump `user_version`:

- `familiar_proposals`: pending proposals, removed on create or dismiss.
- `familiar_installs`: which template each familiar came from, with its example prompts.

Both tables cascade when their familiar is deleted. Nothing is sent to a server: no public listing, no backend, no posting.
