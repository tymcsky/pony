import hljs from "highlight.js/lib/common";
import powershell from "highlight.js/lib/languages/powershell";

hljs.registerLanguage("powershell", powershell);

const EXTENSIONS: Record<string, string> = {
  bat: "shell",
  htm: "xml",
  html: "xml",
  jsonc: "json",
  mts: "typescript",
  ps1: "powershell",
  svelte: "xml",
  svg: "xml",
  toml: "ini",
  vue: "xml",
};
/** Coloring longer text would make the interface wait. */
const MAX_LENGTH = 200_000;

export function languageOf(path: string): string | undefined {
  const extension = path.split(".").at(-1)?.toLowerCase() ?? "";
  const language = EXTENSIONS[extension] ?? extension;
  return hljs.getLanguage(language) ? language : undefined;
}

export function escapeHtml(text: string): string {
  return text.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
}

/** Returns HTML that is safe to insert: the text itself is escaped. */
export function highlight(code: string, language?: string): string {
  if (!language || !hljs.getLanguage(language) || code.length > MAX_LENGTH) return escapeHtml(code);
  return hljs.highlight(code, { language, ignoreIllegals: true }).value;
}

/** Like `highlight`, but one piece of HTML for each line. Colors go on across lines. */
export function highlightLines(code: string, language?: string): string[] {
  const open: string[] = [];
  return highlight(code, language)
    .split("\n")
    .map((line) => {
      const start = open.join("");
      for (const [tag] of line.matchAll(/<span[^>]*>|<\/span>/g)) {
        if (tag === "</span>") open.pop();
        else open.push(tag);
      }
      return start + line + "</span>".repeat(open.length);
    });
}
