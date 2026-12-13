import { Marked } from "marked";

const ESCAPES: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };

export function escapeHtml(text: string): string {
  return text.replace(/[&<>"']/g, (c) => ESCAPES[c]);
}

export const SAFE_LINK = /^(https?:|mailto:)/i;

function formatMobileCode(text: string): string {
  return text
    .split(/(\s+)/)
    .map((part) => {
      const escaped = escapeHtml(part);
      if (/^--?[A-Za-z0-9][A-Za-z0-9._-]*$/.test(part) && part.length <= 24) {
        return `<span class="code-nowrap">${escaped}</span>`;
      }
      return escaped;
    })
    .join("");
}

function makeMarked(externalLinks: boolean) {
  return new Marked({
    gfm: true,
    breaks: true,
    async: false,
    renderer: {
      html({ text }) {
        return escapeHtml(text);
      },
      image({ text }) {
        return escapeHtml(text);
      },
      code({ text, lang }) {
        const cls = lang ? ` class="language-${escapeHtml(lang.split(/\s+/)[0])}"` : "";
        return `<pre><code${cls}>${externalLinks ? formatMobileCode(text) : escapeHtml(text)}</code></pre>\n`;
      },
      codespan({ text }) {
        const short = text.length <= 24 && !text.includes("\n");
        return `<code${short ? ' class="code-short"' : ""}>${escapeHtml(text)}</code>`;
      },
      link({ href, tokens }) {
        const label = this.parser.parseInline(tokens);
        if (!SAFE_LINK.test(href)) return label;
        const extra = externalLinks ? ' target="_blank" rel="noopener noreferrer"' : "";
        return `<a href="${escapeHtml(href)}"${extra}>${label}</a>`;
      },
    },
  });
}

const desktopMarked = makeMarked(false);
const mobileMarked = makeMarked(true);

export function renderMarkdown(text: string, options?: { externalLinks?: boolean }): string {
  return (options?.externalLinks ? mobileMarked : desktopMarked).parse(text) as string;
}

type MdToken = {
  type?: string;
  text?: string;
  raw?: string;
  tokens?: MdToken[];
  items?: MdToken[];
  header?: MdToken[];
  rows?: MdToken[][];
};

function inlinePlain(tokens: MdToken[]): string {
  let out = "";
  for (const token of tokens) {
    switch (token.type) {
      case "codespan":
        out += token.text ?? "";
        break;
      case "image":
        out += token.text?.trim() || "Image";
        break;
      case "br":
        out += " ";
        break;
      case "escape":
        out += token.text ?? "";
        break;
      default:
        if (token.tokens?.length) out += inlinePlain(token.tokens);
        else if (token.text) out += token.text;
        break;
    }
  }
  return out;
}

function collectBlocks(tokens: MdToken[], blocks: string[]) {
  for (const token of tokens) {
    switch (token.type) {
      case "space":
      case "hr":
        break;
      case "code": {
        const line = (token.text ?? "")
          .split("\n")
          .map((l) => l.trim())
          .find(Boolean);
        blocks.push(line || "Code snippet");
        break;
      }
      case "list":
        if (token.items) collectBlocks(token.items, blocks);
        break;
      case "list_item":
      case "blockquote":
        if (token.tokens?.length) collectBlocks(token.tokens, blocks);
        else if (token.text) blocks.push(token.text.trim());
        break;
      case "table":
        if (token.header) {
          const line = token.header.map((c) => (c.tokens ? inlinePlain(c.tokens) : c.text ?? "").trim()).filter(Boolean).join(" ");
          if (line) blocks.push(line);
        }
        if (token.rows) {
          for (const row of token.rows) {
            const line = row.map((c) => (c.tokens ? inlinePlain(c.tokens) : c.text ?? "").trim()).filter(Boolean).join(" ");
            if (line) blocks.push(line);
          }
        }
        break;
      default: {
        const line = token.tokens?.length ? inlinePlain(token.tokens) : token.text ?? "";
        const cleaned = line.replace(/\s+/g, " ").trim();
        if (cleaned) blocks.push(cleaned);
        break;
      }
    }
  }
}

/** Extracts readable plain text from Markdown via the lexer, preserving inline punctuation and code. */
export function markdownToPlainText(text: string): string {
  const trimmed = text.trim();
  if (!trimmed) return "";
  const tokens = desktopMarked.lexer(trimmed) as unknown as MdToken[];
  const blocks: string[] = [];
  collectBlocks(tokens, blocks);
  return blocks.join(" ").replace(/\s+/g, " ").trim();
}
