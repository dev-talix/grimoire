import { getVersion } from "@tauri-apps/api/app";
import { createEffect, createSignal, For, lazy, Loading, Match, onSettled, Show, Switch } from "solid-js";
import type { JSX } from "@solidjs/web";
import { api, createFetch, errorText, onEvent, onMountAsync, type Agent, type DockEdge, type Settings } from "./api";
import BotAvatar from "./BotAvatar";
import { Page, rovingRadioKey, Segmented, Toggle, useFocusTrap } from "./ui";
import { ThemePicker } from "./ThemeEditor";
import { BackupSection } from "./ImportExport";
import { BackgroundSection } from "./BackgroundSettings";
import { appIcon, readMode, setAppIcon, setMode, type AppIconSetting, type ModeSetting } from "./themeStore";
import nightIcon from "./assets/icon-night.svg";
import paperIcon from "./assets/icon-paper.svg";
import { BarsIcon, BellIcon, ChannelIcon, CloseIcon, DownloadIcon, GearIcon, LinkIcon, PaletteIcon, PhoneIcon, PlugIcon, KeyIcon, ScrollIcon, ShieldIcon, TalkIcon, VaultIcon } from "./icons";
import LinkedMacsPage from "./LinkedMacsPage";
import OutsidePage from "./OutsidePage";
import PhonePage from "./PhonePage";
import { shortcutFromKey, shortcutLabel } from "./quick";
import NotificationsPage from "./NotificationsPage";
import UpdatesPage from "./UpdatesPage";
import ModelsPage from "./ModelsPage";
import UsagePage from "./UsagePage";
import PermissionsPage from "./PermissionsPage";
import VaultPage from "./VaultPage";
import "./settings.css";

const SkillsPage = lazy(() => import("./SkillsPage"));
const ChannelsPage = lazy(() => import("./ChannelsPage"));
const ConnectorsPage = lazy(() => import("./ConnectorsPage"));

const APP_ICONS: { value: AppIconSetting; label: string; art: string[] }[] = [
  { value: "auto", label: "Match appearance", art: [paperIcon, nightIcon] },
  { value: "paper", label: "Paper", art: [paperIcon] },
  { value: "night", label: "Night", art: [nightIcon] },
];

function ShortcutRow(props: { name: string; value: string; onChange: (value: string) => void }) {
  const [recording, setRecording] = createSignal(false);
  const recordShortcut = (e: KeyboardEvent) => {
    if (!recording() || e.key === "Tab") return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") return setRecording(false);
    const next = shortcutFromKey(e);
    if (!next) return;
    setRecording(false);
    if (next !== props.value) props.onChange(next);
  };

  return (
    <div class="list-row settings-row">
      <div class="list-main">
        <div class="list-title">Shortcut</div>
      </div>
      <button
        type="button"
        class={["ghost small quick-shortcut", { recording: recording() }]}
        aria-label={recording() ? "Press the new shortcut, or Escape to cancel" : `${props.name} shortcut ${shortcutLabel(props.value)}. Click to change`}
        onClick={() => setRecording(true)}
        onKeyDown={recordShortcut}
        onBlur={() => setRecording(false)}
      >
        {recording() ? "Press keys" : shortcutLabel(props.value)}
      </button>
    </div>
  );
}

function GeneralSettings(props: { agents: Agent[] }) {
  const [settings, setSettings] = createSignal<Settings>({
    claudeBilling: "subscription",
    dockEdge: "off",
    pointEnabled: true,
    pointShortcut: "Alt+Space",
    quickAskEnabled: true,
    quickAskShortcut: "CommandOrControl+Shift+Space",
  });
  const [settingsError, setSettingsError] = createSignal("");
  const [dockError, setDockError] = createSignal("");
  // Familiars left out of the dock; every other one shows, including new ones.
  const [dockHidden, setDockHidden] = createSignal<string[]>([]);
  api.dockHidden().then(setDockHidden, (e) => setDockError(errorText(e)));
  // Dragging a familiar off the dock hides it too.
  onMountAsync(async (keep) => keep(await onEvent<string[]>("dock_hidden", setDockHidden)));
  const showInDock = (id: string, show: boolean) => {
    const before = dockHidden();
    const next = show ? before.filter((other) => other !== id) : [...before, id];
    setDockHidden(next);
    setDockError("");
    api.setDockHidden(next).then(setDockHidden, (e) => {
      setDockHidden(before);
      setDockError(errorText(e));
    });
  };
  api.getSettings().then(setSettings, (e) => setSettingsError(errorText(e)));

  // Saves run one at a time, each on what the last one left, so a refused shortcut can't ride along
  // with the next change. A refused save shows what Grimoire actually kept.
  let saving = Promise.resolve();
  const saveSetting = (patch: Partial<Settings>, setError: (message: string) => void) => {
    setSettings((current) => ({ ...current, ...patch }));
    setError("");
    saving = saving.then(async () => {
      try {
        setSettings(await api.saveSettings({ ...(await api.getSettings()), ...patch }));
        setError("");
      } catch (e) {
        setError(errorText(e));
        await api.getSettings().then(setSettings, () => undefined);
      }
    });
    return saving;
  };

  const changeDock = (next: DockEdge) => {
    if (next !== settings().dockEdge) void saveSetting({ dockEdge: next }, setDockError);
  };

  const [quickError, setQuickError] = createSignal("");
  const [pointError, setPointError] = createSignal("");

  const appVersion = createFetch(() => null, getVersion);

  const [menuBar, setMenuBar] = createSignal(true);
  const [menuBarError, setMenuBarError] = createSignal("");
  api.menuBarVisible().then(setMenuBar, (e) => setMenuBarError(errorText(e)));
  const changeMenuBar = async (on: boolean) => {
    setMenuBar(on);
    setMenuBarError("");
    try {
      await api.setMenuBarVisible(on);
    } catch (e) {
      setMenuBar(!on);
      setMenuBarError(errorText(e));
    }
  };

  return (
    <Page title="General">
      <div class="settings">
        <Show when={settingsError()}><div class="error-box settings-error">{settingsError()}</div></Show>
        <h2 class="section-title">Dock</h2>
        <div class="list">
          <div class="list-row">
            <div class="list-main">
              <div class="list-title">Show familiars on the screen edge</div>
            </div>
            <Segmented
              label="Dock position"
              value={settings().dockEdge}
              options={[
                { value: "off", label: "Off" },
                { value: "left", label: "Left" },
                { value: "right", label: "Right" },
              ]}
              onChange={changeDock}
            />
          </div>
        </div>
        <Show when={settings().dockEdge !== "off" && props.agents.length}>
          <div class="list dock-picks" role="group" aria-label="Familiars in the dock">
            <For each={props.agents}>
              {(agent) => (
                <div class="list-row settings-row">
                  <div class="list-main dock-pick">
                    <BotAvatar avatar={agent.avatar} size={24} alive={false} />
                    <div class="list-title">{agent.name}</div>
                  </div>
                  <Toggle label={`Show ${agent.name} in the dock`} checked={!dockHidden().includes(agent.id)} onChange={(on) => showInDock(agent.id, on)} />
                </div>
              )}
            </For>
          </div>
        </Show>
        <p class="hint settings-footnote">
          Click a familiar in the dock to chat without opening Grimoire. Turn off the ones you don't want there; new familiars show up until you do. While the dock is on, closing the Grimoire window keeps your familiars running.
        </p>
        <Show when={dockError()}>
          <div class="error-box settings-error">{dockError()}</div>
        </Show>

        <h2 class="section-title">Quick Ask</h2>
        <div class="list">
          <div class="list-row settings-row">
            <div class="list-main">
              <div class="list-title">Open Quick Ask from any app</div>
              <p class="settings-detail">Ask a familiar something or answer what it's waiting on, without switching to Grimoire.</p>
            </div>
            <Toggle
              label="Open Quick Ask from any app"
              checked={settings().quickAskEnabled}
              onChange={(on) => void saveSetting({ quickAskEnabled: on }, setQuickError)}
            />
          </div>
          <ShortcutRow name="Quick Ask" value={settings().quickAskShortcut} onChange={(quickAskShortcut) => void saveSetting({ quickAskShortcut }, setQuickError)} />
        </div>
        <p class="hint settings-footnote">
          Use Command, Control, or Option with another key. Grimoire needs no Accessibility or Input Monitoring permission for this. Shortcuts macOS keeps for itself, like ⌘Space for Spotlight, never reach Grimoire.
        </p>
        <Show when={quickError() || settings().quickAskError}>
          {(message) => <div class="error-box settings-error">{message()}</div>}
        </Show>

        <h2 class="section-title">Point and Chat</h2>
        <div class="list">
          <div class="list-row settings-row">
            <div class="list-main">
              <div class="list-title">Open Point and Chat with a shortcut</div>
              <p class="settings-detail">Point at something on your screen and ask a familiar about it. You can also start from the menu bar.</p>
            </div>
            <Toggle
              label="Open Point and Chat with a shortcut"
              checked={settings().pointEnabled}
              onChange={(pointEnabled) => void saveSetting({ pointEnabled }, setPointError)}
            />
          </div>
          <ShortcutRow name="Point and Chat" value={settings().pointShortcut} onChange={(pointShortcut) => void saveSetting({ pointShortcut }, setPointError)} />
        </div>
        <p class="hint settings-footnote">
          Allow Accessibility for automatic selection and Screen Recording for images. Only the selections you send go to your familiar.
        </p>
        <Show when={pointError() || settings().pointError}>
          {(message) => <div class="error-box settings-error">{message()}</div>}
        </Show>

        <h2 class="section-title">Menu bar</h2>
        <div class="list">
          <div class="list-row settings-row">
            <div class="list-main">
              <div class="list-title">Show Grimoire in the menu bar</div>
              <p class="settings-detail">Lists your familiars and how many are working. Click one to open its chat.</p>
            </div>
            <Toggle label="Show Grimoire in the menu bar" checked={menuBar()} onChange={(on) => void changeMenuBar(on)} />
          </div>
        </div>
        <Show when={menuBarError()}>
          <div class="error-box settings-error">{menuBarError()}</div>
        </Show>

        <BackgroundSection />

        <BackupSection />

        <h2 class="section-title">About</h2>
        <div class="list">
          <div class="list-row">
            <div class="list-main">
              <div class="list-title">Grimoire</div>
              <p class="settings-detail">
                Grimoire keeps its data on this Mac in <code>~/Library/Application Support/dev.talix.grimoire</code>.
              </p>
            </div>
            <span class="settings-value">Version {appVersion() ?? "0.5.0"}</span>
          </div>
        </div>
      </div>
    </Page>
  );
}

function AppearanceSettings() {
  const [mode, setModeSignal] = createSignal<ModeSetting>(readMode());
  const changeMode = (next: ModeSetting) => {
    setModeSignal(next);
    setMode(next);
  };
  const agents = createFetch(() => null, api.listAgents);

  return (
    <Page title="Appearance">
      <div class="settings">
        <h2 class="section-title">Theme</h2>
        <div class="list">
          <div class="list-row">
            <div class="list-main">
              <div class="list-title">Mode</div>
            </div>
            <Segmented
              label="Mode"
              value={mode()}
              options={[
                { value: "system", label: "System" },
                { value: "light", label: "Light" },
                { value: "dark", label: "Dark" },
              ]}
              onChange={changeMode}
            />
          </div>
        </div>
        <ThemePicker mode={mode()} agents={agents() ?? []} />

        <h2 class="section-title">App icon</h2>
        <div
          class="icon-choices"
          role="radiogroup"
          aria-label="App icon"
          ref={(el) => {
            el.dataset.radioGroup = "app-icon";
          }}
        >
          <For each={APP_ICONS}>
            {(option, index) => (
              <button
                type="button"
                role="radio"
                aria-checked={appIcon() === option.value ? "true" : "false"}
                tabindex={appIcon() === option.value ? 0 : -1}
                class={["icon-choice", { selected: appIcon() === option.value }]}
                onClick={() => setAppIcon(option.value)}
                onKeyDown={(e) =>
                  rovingRadioKey(
                    e,
                    index(),
                    APP_ICONS.length,
                    (next) => setAppIcon(APP_ICONS[next].value),
                    e.currentTarget.closest<HTMLElement>('[role="radiogroup"]') ?? undefined,
                  )
                }
              >
                <span class="icon-choice-art">
                  <For each={option.art}>{(src) => <img src={src} alt="" />}</For>
                </span>
                <span>{option.label}</span>
              </button>
            )}
          </For>
        </div>
        <p class="hint settings-footnote">The Dock shows your choice while Grimoire is open. Finder and a closed Dock icon keep the paper one.</p>
      </div>
    </Page>
  );
}

export type SettingsSection = "general" | "models" | "appearance" | "notifications" | "vault" | "connectors" | "permissions" | "links" | "phone" | "usage" | "updates" | "channels" | "outside" | "skills";

/** The sections, with words the ⌘K palette also finds them by. */
export const SETTINGS_SECTIONS: { id: SettingsSection; label: string; icon: () => JSX.Element; keywords: string }[] = [
  { id: "general", label: "General", icon: GearIcon, keywords: "dock about menu bar quick ask shortcut hotkey background login awake sleep" },
  { id: "models", label: "Models & plans", icon: KeyIcon, keywords: "accounts providers subscriptions sign in codex chatgpt claude antigravity grok build muse code meta github copilot opencode zen google gemini xai deepseek openrouter mistral groq moonshot kimi zai glm minimax acp registry agents local command billing api key local ollama lm studio" },
  { id: "appearance", label: "Appearance", icon: PaletteIcon, keywords: "theme dark light mode app icon colors" },
  { id: "notifications", label: "Notifications", icon: BellIcon, keywords: "alerts banners finished approvals rituals" },
  { id: "vault", label: "Vault", icon: VaultIcon, keywords: "keychain passwords passkeys logins api keys cards secrets" },
  { id: "connectors", label: "Connectors", icon: PlugIcon, keywords: "mcp servers linear notion github sentry jira oauth sign in apps integrations convex shadcn mailgun" },
  { id: "permissions", label: "Permissions", icon: ShieldIcon, keywords: "approvals rules commands ask allow" },
  { id: "links", label: "Linked Macs", icon: LinkIcon, keywords: "link pair tailscale tailnet other mac devices" },
  { id: "phone", label: "Phone", icon: PhoneIcon, keywords: "phone iphone android mobile companion pair tailscale" },
  { id: "usage", label: "Usage", icon: BarsIcon, keywords: "tokens plan limits rate" },
  { id: "updates", label: "Updates", icon: DownloadIcon, keywords: "version release download" },
  { id: "channels", label: "Channels", icon: ChannelIcon, keywords: "gmail slack daily brief telegram bot botfather discord whatsapp chat messages away alerts" },
  { id: "outside", label: "Outside agents", icon: TalkIcon, keywords: "grok bot grokbot claude code mcp server oauth public address tailscale funnel api apps" },
  { id: "skills", label: "Skills", icon: ScrollIcon, keywords: "skill.md agent skills instructions procedures github import" },
];

const SETTINGS_GROUPS: { label: string; ids: SettingsSection[] }[] = [
  { label: "Workspace", ids: ["general", "models", "usage", "skills"] },
  { label: "Connections", ids: ["connectors", "channels", "outside", "links", "phone", "vault"] },
  { label: "Preferences", ids: ["appearance", "notifications", "permissions", "updates"] },
];

export default function SettingsPage(props: { section?: SettingsSection; agents: Agent[] }) {
  const [section, setSection] = createSignal<SettingsSection>(props.section ?? "general");
  // Follow requests to jump to a section, like the sidebar's update notice.
  createEffect(
    () => props.section,
    (next) => {
      if (next) setSection(next);
    },
  );
  const appVersion = createFetch(() => null, getVersion);
  const byId = (id: SettingsSection) => SETTINGS_SECTIONS.find((item) => item.id === id)!;
  let contentEl!: HTMLDivElement;
  let navEl!: HTMLElement;

  const trackOverflow = (el: HTMLElement) => {
    const update = () => {
      const more = el.scrollHeight - el.scrollTop - el.clientHeight > 12;
      el.toggleAttribute("data-more-below", more);
    };
    update();
    el.addEventListener("scroll", update, { passive: true });
    const ro = new ResizeObserver(update);
    ro.observe(el);
    if (el.firstElementChild) ro.observe(el.firstElementChild);
    return () => {
      el.removeEventListener("scroll", update);
      ro.disconnect();
    };
  };

  onSettled(() => (navEl ? trackOverflow(navEl) : undefined));

  // Show a soft bottom scroll fade only while additional content sits below the viewport.
  createEffect(section, () => {
    let cleanup: (() => void) | undefined;
    const raf = requestAnimationFrame(() => {
      const body = contentEl?.querySelector<HTMLElement>(".page-body");
      if (body) cleanup = trackOverflow(body);
    });
    return () => {
      cancelAnimationFrame(raf);
      cleanup?.();
    };
  });

  return (
    <div class="settings-shell">
      <nav ref={navEl} class="settings-nav" aria-label="Settings sections" data-tauri-drag-region>
        <For each={SETTINGS_GROUPS}>
          {(group) => (
            <div class="settings-nav-section">
              <div class="settings-nav-label">{group.label}</div>
              <For each={group.ids}>
                {(id) => {
                  const item = byId(id);
                  return (
                    <button
                      type="button"
                      class={["nav-item", { active: section() === item.id }]}
                      aria-current={section() === item.id ? "page" : undefined}
                      onClick={() => setSection(item.id)}
                    >
                      <item.icon />
                      <span>{item.label}</span>
                    </button>
                  );
                }}
              </For>
            </div>
          )}
        </For>
      </nav>
      <div ref={contentEl} class="settings-content" data-section={section()}>
        <Switch>
          <Match when={section() === "general"}>
            <GeneralSettings agents={props.agents} />
          </Match>
          <Match when={section() === "models"}>
            <ModelsPage />
          </Match>
          <Match when={section() === "appearance"}>
            <AppearanceSettings />
          </Match>
          <Match when={section() === "notifications"}>
            <NotificationsPage />
          </Match>
          <Match when={section() === "vault"}>
            <VaultPage agents={props.agents} />
          </Match>
          <Match when={section() === "connectors"}>
            <Loading fallback={<p role="status">Loading…</p>}>
              <ConnectorsPage agents={props.agents} onOpenSection={setSection} />
            </Loading>
          </Match>
          <Match when={section() === "permissions"}>
            <PermissionsPage onOpenVault={() => setSection("vault")} />
          </Match>
          <Match when={section() === "links"}>
            <LinkedMacsPage />
          </Match>
          <Match when={section() === "phone"}>
            <PhonePage />
          </Match>
          <Match when={section() === "usage"}>
            <UsagePage agents={props.agents} />
          </Match>
          <Match when={section() === "updates"}>
            <UpdatesPage version={appVersion() ?? "0.5.0"} />
          </Match>
          <Match when={section() === "channels"}>
            <Loading fallback={<p role="status">Loading…</p>}>
              <ChannelsPage />
            </Loading>
          </Match>
          <Match when={section() === "outside"}>
            <OutsidePage />
          </Match>
          <Match when={section() === "skills"}>
            <Loading fallback={<p role="status">Loading…</p>}>
              <SkillsPage agents={props.agents} />
            </Loading>
          </Match>
        </Switch>
      </div>
    </div>
  );
}

/** Settings over the app, closed with the X, Escape, or a click outside. */
export function SettingsDialog(props: { section: SettingsSection; agents: Agent[]; onClose: () => void }) {
  let dialog!: HTMLDivElement;
  const [closing, setClosing] = createSignal(false);
  let closeTimer: number | undefined;
  const dismiss = () => {
    if (closing()) return;
    setClosing(true);
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      props.onClose();
      return;
    }
    closeTimer = window.setTimeout(() => props.onClose(), 140);
  };
  useFocusTrap(() => dialog);
  const onKey = (e: KeyboardEvent) => {
    // A sheet opened from Settings or an active shortcut recorder takes Escape first.
    if (e.key === "Escape" && !e.defaultPrevented && !document.querySelector(".sheet-backdrop")) {
      e.preventDefault();
      dismiss();
    }
  };
  onSettled(() => {
    window.addEventListener("keydown", onKey);
    return () => {
      clearTimeout(closeTimer);
      window.removeEventListener("keydown", onKey);
    };
  });
  return (
    <div class={["settings-backdrop", { closing: closing() }]} onClick={(e) => e.target === e.currentTarget && dismiss()}>
      <div ref={dialog} class={["settings-dialog", { closing: closing() }]} role="dialog" aria-modal="true" aria-label="Settings" tabindex="-1">
        <button type="button" class="icon-button settings-close" aria-label="Close settings" title="Close (Esc)" onClick={dismiss}>
          <CloseIcon />
        </button>
        <SettingsPage agents={props.agents} section={props.section} />
      </div>
    </div>
  );
}
