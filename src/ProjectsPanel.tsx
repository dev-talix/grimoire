import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import BotAvatar from "./BotAvatar";
import { errorText, onMountAsync, relativeTime, type Agent } from "./api";
import { canJoin, formatSize, incoming, isConflict, STATUS_LABELS, type Project, type Transfer } from "./projects";
import { EmptyState, Page } from "./ui";
import "./projects.css";

/** Projects: groups of familiars that share files. The person picks members and answers files waiting for a familiar. */
export default function ProjectsPanel(props: { agents: Agent[] }) {
  const [projects, setProjects] = createSignal<Project[]>([]);
  const [loaded, setLoaded] = createSignal(false);
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  /** The project being edited: "new", a project id, or null. */
  const [editing, setEditing] = createSignal<string | null>(null);
  /** A waiting file whose name is already taken in the recipient's workspace. */
  const [conflict, setConflict] = createSignal<string | null>(null);
  const [confirmDelete, setConfirmDelete] = createSignal<string | null>(null);
  let confirmTimer: number | undefined;
  onCleanup(() => clearTimeout(confirmTimer));

  const load = () =>
    invoke<Project[]>("project_list").then(
      (list) => {
        setProjects(list);
        setLoaded(true);
      },
      (e) => {
        setError(errorText(e));
        setLoaded(true);
      },
    );
  onMountAsync(async (keep) => {
    for (const name of ["projects_changed", "agents_changed"]) {
      keep(await listen(name, () => void load()));
    }
    await load();
  });

  const names = createMemo(() => Object.fromEntries(props.agents.map((a) => [a.id, a.name])));
  const nameOf = (id: string | null) => (id ? (names()[id] ?? "a deleted familiar") : "someone");
  const agentOf = (id: string) => props.agents.find((a) => a.id === id);
  const waiting = createMemo(() => incoming(projects()));

  const run = async (action: () => Promise<unknown>) => {
    setError("");
    setBusy(true);
    try {
      await action();
      await load();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const accept = (transfer: Transfer, replace: boolean) =>
    run(async () => {
      try {
        await invoke("project_accept_transfer", { id: transfer.id, replace });
        setConflict(null);
      } catch (e) {
        if (!replace && isConflict(errorText(e))) {
          setConflict(transfer.id);
          return;
        }
        throw e;
      }
    });
  const decline = (transfer: Transfer) => run(() => invoke("project_decline_transfer", { id: transfer.id }));

  const remove = (project: Project) => {
    if (confirmDelete() !== project.id) {
      setConfirmDelete(project.id);
      clearTimeout(confirmTimer);
      confirmTimer = window.setTimeout(() => setConfirmDelete(null), 4000);
      return;
    }
    setConfirmDelete(null);
    setEditing(null);
    void run(() => invoke("project_delete", { id: project.id }));
  };

  return (
    <Page
      title="Projects"
      actions={
        <button class="ghost small" disabled={editing() === "new"} onClick={() => setEditing("new")}>
          New project
        </button>
      }
    >
      <div class="projects">
        <Show when={error()}>
          <p class="error-box" role="alert">
            {error()}
          </p>
        </Show>

        <Show when={editing() === "new"}>
          <ProjectForm agents={props.agents} busy={busy()} onCancel={() => setEditing(null)} onSave={(name, members) => run(async () => {
            await invoke("project_create", { name, members });
            setEditing(null);
          })} />
        </Show>

        <Show when={waiting().length > 0}>
          <h2 class="section-title">Incoming files</h2>
          <div class="list">
            <For each={waiting()}>
              {({ project, transfer }) => (
                <div class="list-row project-incoming">
                  <div class="list-main">
                    <span class="list-title">{transfer.name}</span>
                    <span class="list-sub">
                      {nameOf(transfer.fromId)} sent it to {nameOf(transfer.toId)} in {project.name} · {formatSize(transfer.size)} · {relativeTime(transfer.createdAt)}
                    </span>
                    <Show when={transfer.note}>{(note) => <span class="project-note">{note()}</span>}</Show>
                    <Show when={conflict() === transfer.id}>
                      <span class="project-conflict" role="alert">
                        {nameOf(transfer.toId)}'s workspace already has a file called {transfer.name}.
                      </span>
                    </Show>
                  </div>
                  <div class="list-actions">
                    <Show
                      when={conflict() === transfer.id}
                      fallback={
                        <button class="ghost small" disabled={busy()} onClick={() => void accept(transfer, false)}>
                          Accept
                        </button>
                      }
                    >
                      <button class="ghost small danger" disabled={busy()} onClick={() => void accept(transfer, true)}>
                        Replace it
                      </button>
                    </Show>
                    <button class="ghost small" disabled={busy()} onClick={() => void decline(transfer)}>
                      Decline
                    </button>
                  </div>
                </div>
              )}
            </For>
          </div>
        </Show>

        <Show when={loaded() && projects().length === 0 && editing() !== "new"}>
          <EmptyState
            title="No projects yet"
            body="A project lets the familiars you pick share files. Each one publishes from its own workspace, copies what others shared, or sends a file to one member, who accepts it before it lands."
            action={
              <button class="primary" onClick={() => setEditing("new")}>
                New project
              </button>
            }
          />
        </Show>

        <For each={projects()}>
          {(project) => (
            <section class="project">
              <Show
                when={editing() === project.id}
                fallback={
                  <div class="project-head">
                    <h2>{project.name}</h2>
                    <div class="project-members">
                      <For each={project.members}>
                        {(id) => (
                          <span class="project-member" title={nameOf(id)}>
                            <Show when={agentOf(id)}>{(a) => <BotAvatar avatar={a().avatar} size={18} alive={false} />}</Show>
                            <span>{nameOf(id)}</span>
                          </span>
                        )}
                      </For>
                    </div>
                    <span class="spacer" />
                    <button class="ghost small" onClick={() => setEditing(project.id)}>
                      Edit
                    </button>
                  </div>
                }
              >
                <ProjectForm
                  agents={props.agents}
                  project={project}
                  busy={busy()}
                  onCancel={() => setEditing(null)}
                  onSave={(name, members) =>
                    run(async () => {
                      await invoke("project_update", { id: project.id, name, members });
                      setEditing(null);
                    })
                  }
                  onDelete={() => remove(project)}
                  confirmingDelete={confirmDelete() === project.id}
                />
              </Show>

              <Show when={project.files.length > 0} fallback={<p class="hint">No shared files yet. A member publishes one with its project tools.</p>}>
                <div class="list">
                  <For each={project.files}>
                    {(file) => (
                      <div class="list-row">
                        <div class="list-main">
                          <span class="list-title">{file.name}</span>
                          <span class="list-sub">
                            {formatSize(file.size)} · published by {nameOf(file.publishedBy)} {relativeTime(file.publishedAt)}
                          </span>
                        </div>
                        <div class="list-actions">
                          <button
                            class="ghost small"
                            disabled={busy()}
                            onClick={() => void run(() => invoke("project_remove_file", { projectId: project.id, fileId: file.id }))}
                          >
                            Remove
                          </button>
                        </div>
                      </div>
                    )}
                  </For>
                </div>
              </Show>

              <Show when={project.transfers.some((t) => t.status !== "waiting")}>
                <details class="project-history">
                  <summary>Recent transfers</summary>
                  <ul>
                    <For each={project.transfers.filter((t) => t.status !== "waiting")}>
                      {(t) => (
                        <li>
                          <span class={["project-status", t.status]}>{STATUS_LABELS[t.status]}</span> {t.name}, {nameOf(t.fromId)} to {nameOf(t.toId)}
                          <Show when={t.savedAs}>{(path) => <>, saved as {path()}</>}</Show> · {relativeTime(t.closedAt ?? t.createdAt)}
                        </li>
                      )}
                    </For>
                  </ul>
                </details>
              </Show>
            </section>
          )}
        </For>
      </div>
    </Page>
  );
}

function ProjectForm(props: {
  agents: Agent[];
  project?: Project;
  busy: boolean;
  onCancel: () => void;
  onSave: (name: string, members: string[]) => void;
  onDelete?: () => void;
  confirmingDelete?: boolean;
}) {
  const [name, setName] = createSignal(props.project?.name ?? "");
  const [members, setMembers] = createSignal<string[]>(props.project?.members ?? []);
  const eligible = createMemo(() => props.agents.filter(canJoin));
  const toggle = (id: string) => setMembers((list) => (list.includes(id) ? list.filter((m) => m !== id) : [...list, id]));
  // Removing a member also expires files waiting for or from it.
  const dropping = createMemo(() => (props.project?.transfers ?? []).filter((t) => t.status === "waiting" && (!members().includes(t.fromId) || !members().includes(t.toId))).length);

  return (
    <form
      class="project-form"
      onSubmit={(e) => {
        e.preventDefault();
        props.onSave(name().trim(), members());
      }}
    >
      <label class="field">
        <span>Name</span>
        <input required maxlength={80} value={name()} placeholder="Launch" onInput={(e) => setName(e.currentTarget.value)} />
      </label>
      <div class="field">
        <span>Members</span>
        <Show when={eligible().length > 0} fallback={<p class="hint">No familiar on this Mac can join yet. Projects need a familiar with tools, like a Claude or Codex one, on this Mac.</p>}>
          <div class="project-picks">
            <For each={eligible()}>
              {(agent) => (
                <label class={["project-pick", { on: members().includes(agent.id) }]}>
                  <input type="checkbox" checked={members().includes(agent.id)} onChange={() => toggle(agent.id)} />
                  <BotAvatar avatar={agent.avatar} size={22} alive={false} />
                  <span>{agent.name}</span>
                </label>
              )}
            </For>
          </div>
        </Show>
        <p class="hint">Members can publish files from their workspace, copy shared files into it, and send files to each other. Familiars on other Macs and local models can't join.</p>
        <Show when={dropping() > 0}>
          <p class="hint project-conflict">
            {dropping()} waiting {dropping() === 1 ? "file expires" : "files expire"} when you remove its member.
          </p>
        </Show>
      </div>
      <div class="form-actions">
        <Show when={props.onDelete}>
          <button type="button" class="ghost danger" onClick={() => props.onDelete?.()}>
            {props.confirmingDelete ? "Click again to delete" : "Delete project"}
          </button>
        </Show>
        <span class="spacer" />
        <button type="button" class="ghost" onClick={() => props.onCancel()}>
          Cancel
        </button>
        <button type="submit" class="primary" disabled={props.busy || !name().trim() || members().length === 0}>
          {props.project ? "Save" : "Create project"}
        </button>
      </div>
    </form>
  );
}
