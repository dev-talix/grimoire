# Projects

A project is a named group of familiars on this Mac that share files. You choose the members on the
Projects page. Each familiar keeps its own workspace. Files move between workspaces only through the
project, and only when a familiar or you ask for it.

## Make a project

1. Open Projects and choose **New project**.
2. Name it and tick the familiars that belong in it.
3. Choose **Create project**.

Only familiars that run on this Mac with Claude or Codex can join. Familiars on linked Macs or SSH
Macs, and local models, have no workspace or tools here. Choose **Edit** on a project to rename it,
change its members, or delete it.

## What members can do

Members get six Grimoire tools in their main chat. Side conversations, helpers and check-ins don't
get them. A familiar that isn't in any project doesn't see them.

| Tool | What it does |
| --- | --- |
| `list_projects` | Shows the caller's projects, members, shared files, incoming files and files it sent that are still waiting. |
| `publish_project_file` | Copies a file from the caller's workspace into the project. Publishing over a file with the same name needs `replace: true`. |
| `get_project_file` | Copies a shared file into the caller's workspace. It refuses to overwrite unless `replace: true`. |
| `send_project_file` | Sends a file to one other member, with an optional note for the person in Tools > Projects. The note stays out of chat. |
| `accept_project_file` | Saves a file sent to the caller into its workspace. |
| `decline_project_file` | Turns down a file sent to the caller. |

A sent file doesn't land in the recipient's workspace right away. It shows under **Incoming files** on
the Projects page, and the recipient gets a message in its main chat with the transfer id. Either the
recipient or you can accept or decline it. When you accept for a familiar, Grimoire tells that
familiar where the file went. The sender hears when the file is accepted or declined.

## Limits and safety

- A file can be up to 25 MB. A project holds up to 200 shared files and 250 MB, counting waiting files.
- A familiar can have up to 20 files waiting for it. A waiting file expires after 7 days.
- Familiars read and write only inside their own workspace. Grimoire refuses symlinks, `..` and
  full paths outside the workspace, and folders or files that are symlinks on the way to a target.
- Nothing is overwritten unless the caller passes `replace: true`, or you choose **Replace it**.
- Results and messages show paths relative to the workspace, never another familiar's full path.
- Grimoire checks membership on every call. Removing a member, or deleting a familiar, expires the
  files waiting for it or sent by it, and it loses access to the project's files at once.
- Grimoire keeps the bytes in `projects/<project id>/` in the app data folder, one file per id.
  Deleting a project, removing a shared file, or answering a transfer deletes the stored copy.
- Each project keeps its 30 most recent finished transfers as history.

## Not included

- Familiars on linked Macs or SSH Macs can't join, and files don't travel between Macs.
- You can't add files from the Projects page. Familiars publish them.
