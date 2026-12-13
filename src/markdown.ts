import { openUrl } from "@tauri-apps/plugin-opener";
import { escapeHtml, renderMarkdown, SAFE_LINK } from "./markdownCore";

export { escapeHtml, renderMarkdown };

export function openLinks(event: MouseEvent) {
  const anchor = (event.target as HTMLElement).closest("a");
  if (!anchor) return;
  event.preventDefault();
  const href = anchor.getAttribute("href") ?? "";
  if (SAFE_LINK.test(href)) void openUrl(href);
}
