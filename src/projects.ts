import { isTextOnly, type Agent } from "./api";

export interface SharedFile {
  id: string;
  name: string;
  size: number;
  /** The familiar that published it. It stays after that familiar leaves. */
  publishedBy: string | null;
  publishedAt: number;
}

export type TransferStatus = "waiting" | "accepted" | "declined" | "expired";

export interface Transfer {
  id: string;
  projectId: string;
  fromId: string;
  toId: string;
  name: string;
  size: number;
  note: string | null;
  status: TransferStatus;
  /** Where it went in the recipient's workspace, relative to it. */
  savedAs: string | null;
  createdAt: number;
  closedAt: number | null;
}

export interface Project {
  id: string;
  name: string;
  createdAt: number;
  members: string[];
  files: SharedFile[];
  /** Waiting ones first, then the latest finished ones. */
  transfers: Transfer[];
}

export const STATUS_LABELS: Record<TransferStatus, string> = {
  waiting: "Waiting",
  accepted: "Accepted",
  declined: "Declined",
  expired: "Expired",
};

/** Projects hold familiars on this Mac that use tools and files. */
export const canJoin = (agent: Agent) => !agent.host && !agent.home && !isTextOnly(agent.provider);

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} bytes`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** Every file waiting to be accepted, across projects, oldest first. */
export function incoming(projects: Project[]): { project: Project; transfer: Transfer }[] {
  return projects
    .flatMap((project) => project.transfers.filter((t) => t.status === "waiting").map((transfer) => ({ project, transfer })))
    .sort((a, b) => a.transfer.createdAt - b.transfer.createdAt);
}

/** Accepting refuses to overwrite a file already in the workspace; the page then offers to replace it. */
export const isConflict = (error: string) => error.includes("already exists");
