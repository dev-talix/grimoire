import { createSignal, For, Show } from "solid-js";
import BotAvatar from "./BotAvatar";
import { inkFor } from "./avatar";
import { api, errorText, onEvent, onMountAsync, type Agent, type ApprovalDecision, type ApprovalRequest } from "./api";
import { Shield } from "./Shield";

/** Where the person types a password or key a familiar asked for. The card stays until it's handed over. */
function SecretForm(props: { request: ApprovalRequest; onGiven: () => void; onDeny: () => void }) {
  const login = () => props.request.secret!.kind === "login";
  const [username, setUsername] = createSignal(props.request.secret!.username ?? "");
  const [value, setValue] = createSignal("");
  const [save, setSave] = createSignal(true);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const give = async (e: SubmitEvent) => {
    e.preventDefault();
    setBusy(true);
    setError("");
    try {
      await api.giveRequestedSecret(props.request.id, username() || null, value(), save());
      props.onGiven();
    } catch (err) {
      setError(errorText(err));
      setBusy(false);
    }
  };
  return (
    <form class="approval-secret" onSubmit={give}>
      <Show when={login()}>
        <label>
          <span>Username or email</span>
          <input value={username()} autocomplete="off" spellcheck={false} onInput={(e) => setUsername(e.currentTarget.value)} />
        </label>
      </Show>
      <label>
        <span>{login() ? "Password" : "API key"}</span>
        <input type="password" value={value()} autocomplete="off" onInput={(e) => setValue(e.currentTarget.value)} />
      </label>
      <label class="approval-save">
        <input type="checkbox" checked={save()} onChange={(e) => setSave(e.currentTarget.checked)} />
        <span>Save to my vault as {props.request.secret!.name}</span>
      </label>
      <p class="approval-detail">{save() ? "The model never sees it." : "Grimoire won't keep it. The model never sees it."}</p>
      <Show when={error()}>
        <p class="error-box" role="alert">
          {error()}
        </p>
      </Show>
      <div class="approval-actions">
        <button type="button" class="ghost small" onClick={props.onDeny}>
          Not now
        </button>
        <span class="spacer" />
        <button type="submit" class="primary small" disabled={busy() || !value().trim()}>
          {save() ? "Save and use once" : "Use once"}
        </button>
      </div>
    </form>
  );
}

/** Familiars' requests that wait on the person, shown in the corner until answered or timed out. */
export default function Approvals(props: { agents: Agent[] }) {
  const [requests, setRequests] = createSignal<ApprovalRequest[]>([]);
  const [error, setError] = createSignal("");
  const drop = (id: string) => setRequests((list) => list.filter((r) => r.id !== id));

  onMountAsync(async (keep) => {
    keep(await onEvent<ApprovalRequest>("approval_requested", (request) => setRequests((list) => [...list.filter((r) => r.id !== request.id), request])));
    keep(await onEvent<string>("approval_closed", drop));
    // Requests sent before this window loaded.
    const waiting = await api.waitingApprovals();
    setRequests((list) => [...list, ...waiting.filter((w) => !list.some((r) => r.id === w.id))]);
  });

  const answer = async (request: ApprovalRequest, decision: ApprovalDecision) => {
    setError("");
    drop(request.id);
    try {
      await api.answerApproval(request.id, decision);
    } catch (e) {
      setError(errorText(e));
    }
  };

  return (
    <Show when={requests().length > 0 || error()}>
      <Shield place="corner">
        <div class="approvals" role="region" aria-label="Requests from familiars">
          <For each={requests()}>
            {(request) => {
              const agent = () => props.agents.find((a) => a.id === request.agentId);
              return (
                <div class="approval" role="alertdialog" aria-label={request.title} style={agent() ? { "--agent": agent()!.avatar.color, "--agent-ink": inkFor(agent()!.avatar.color) } : undefined}>
                  <div class="approval-head">
                    <Show when={agent()}>{(a) => <BotAvatar avatar={a().avatar} size={28} mood="concerned" />}</Show>
                    <div>
                      <p class="approval-title">{request.title}</p>
                      <Show when={request.kind === "command"} fallback={<p class="approval-detail">{request.detail}</p>}>
                        <pre class="approval-command">{request.detail}</pre>
                      </Show>
                    </div>
                  </div>
                  <Show
                    when={!request.secret}
                    fallback={<SecretForm request={request} onGiven={() => drop(request.id)} onDeny={() => void answer(request, "deny")} />}
                  >
                    <div class="approval-actions">
                      <button class="ghost small" onClick={() => void answer(request, "deny")}>
                        Deny
                      </button>
                      <span class="spacer" />
                      <Show when={request.canRemember}>
                        <button class="ghost small" onClick={() => void answer(request, "always")}>
                          Always allow
                        </button>
                      </Show>
                      <button class="primary small" onClick={() => void answer(request, "once")}>
                        Allow once
                      </button>
                    </div>
                  </Show>
                </div>
              );
            }}
          </For>
          <Show when={error()}>
            <p class="error-box" role="alert">
              {error()}
            </p>
          </Show>
        </div>
      </Shield>
    </Show>
  );
}
