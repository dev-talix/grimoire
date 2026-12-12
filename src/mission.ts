import type { Mission, MissionJob } from "./api";

export const STATE_LABELS: Record<MissionJob["state"], string> = {
  running: "Working",
  queued: "Queued",
  paused: "Paused",
  interrupted: "Cut off",
};

/** Whether the job's message can go back in the composer: the person's own text, with no files to stage again. */
export const canRetry = (job: MissionJob) =>
  (job.state === "paused" || job.state === "interrupted") && !job.source && !job.hasAttachments && job.text.trim().length > 0;

export const canClear = (job: MissionJob) => job.state === "paused" || job.state === "interrupted";

/** The first line of the message, without Markdown marks. */
export function summary(text: string): string {
  const line = text
    .split("\n")
    .map((l) => l.replace(/^[#>*\-\s]+/, "").replace(/[`*_]/g, "").trim())
    .find((l) => l.length > 0);
  return line ?? "(no text)";
}

/** What the person should know before acting on the job. */
export function jobNote(job: MissionJob): string | null {
  switch (job.state) {
    case "running":
      return null;
    case "queued":
      return "Runs after the current turn.";
    case "paused":
      return job.reason ?? "Paused before it finished. The chat says why.";
    case "interrupted": {
      const steps = job.toolSteps === 1 ? "1 tool step" : `${job.toolSteps} tool steps`;
      const after = job.toolSteps ? ` It took ${steps} first, so check what already happened before you retry.` : " It hadn't used any tools yet.";
      return `${job.reason ?? "It stopped before it finished."}${after}`;
    }
  }
}

/** Whether Mission Control has anything to show. */
export const isEmpty = (mission: Mission | undefined) => !mission || (!mission.jobs.length && !mission.casts.length);
