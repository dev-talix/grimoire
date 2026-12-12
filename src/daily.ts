import { invoke } from "@tauri-apps/api/core";

export const sources = {
  grimoire: ["Grimoire", "Open decisions, drafts and today’s rituals"],
  calendar: ["Calendar", "Upcoming and ongoing events today"],
  reminders: ["Reminders", "Overdue tasks and reminders due today"],
  mail: ["Apple Mail", "Latest inbox messages from the past 24 hours"],
  gmail: ["Gmail", "Unread inbox subjects and senders"],
  slack: ["Slack", "Recent mentions in your workspace"],
  github: ["GitHub", "Open pull requests awaiting your review"],
  linear: ["Linear", "Recent issues assigned to you"],
  clickup: ["ClickUp", "Open tasks assigned to you"],
} as const;

export type Source = keyof typeof sources;
export const sourceIds = Object.keys(sources) as Source[];

export type Preferences = { sources: Source[]; time: string | null };
export type Section = {
  source: Source;
  checkedAt: number | null;
  error: string | null;
  items: { title: string; detail: string; url: string | null; endsAt?: number }[];
};
export type Brief = { id: string; startedAt: number; scheduled: boolean; sections: Section[] };
export type Journal = { preferences: Preferences; briefs: Brief[]; active: string | null };

export const daily = {
  load: () => invoke<Journal>("daily_briefs"),
  save: (preferences: Preferences) => invoke<void>("configure_brief", { preferences }),
  prepare: (retry: string | null = null) => invoke<string>("prepare_day", { retry }),
  remove: (id: string) => invoke<void>("delete_brief", { id }),
  openApp: (source: Source) => invoke<void>("open_daily_app", { source }),
};

export function completed(section: Section) {
  return section.checkedAt !== null && section.error === null;
}

export function briefStatus(brief: Brief, active: string | null) {
  const done = brief.sections.filter(completed).length;
  const total = brief.sections.length;
  const count = brief.sections.reduce((n, section) => n + section.items.length, 0);
  const running = brief.id === active;
  const state = running ? "Checking sources" : done === total ? "Complete" : "Needs attention";
  const progress = done === total
    ? done + (done === 1 ? " source checked" : " sources checked")
    : done + " of " + total + (total === 1 ? " source checked" : " sources checked");
  return { done, total, count, running, state, progress };
}

export function canRetry(brief: Brief, config: Preferences, now: number) {
  const unfinished = brief.sections.filter((section) => !completed(section));
  return new Date(now).toDateString() === new Date(brief.startedAt).toDateString()
    && unfinished.length > 0 && unfinished.every((section) => config.sources.includes(section.source));
}

export function remainingEvents(brief: Brief | undefined, now: number) {
  if (!brief || new Date(now).toDateString() !== new Date(brief.startedAt).toDateString()) return [];
  const calendar = brief.sections.find((s) => s.source === "calendar" && completed(s));
  return calendar?.items.filter((item) => item.endsAt && item.endsAt > now).slice(0, 3) ?? [];
}
