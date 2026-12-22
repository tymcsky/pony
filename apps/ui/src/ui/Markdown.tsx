import DOMPurify from "dompurify";
import { Marked } from "marked";
import { memo, type MouseEvent, useMemo } from "react";
import { namedFile } from "../session";
import { attempt, call, copy, openFile } from "../store";
import { escapeHtml, highlight } from "./highlight";

const marked = new Marked({
  gfm: true,
  renderer: {
    code({ text, lang }) {
      const language = lang?.split(/[\s,{]/)[0]?.toLowerCase();
      return `<div class="code"><button type="button" data-copy>Copy</button><pre><code>${highlight(text, language)}</code></pre></div>`;
    },
    codespan({ text }) {
      const file = namedFile(text);
      const code = `<code>${escapeHtml(text)}</code>`;
      if (!file) return code;
      return `<a href="#" data-file="${escapeHtml(file.path)}" data-line="${file.line ?? ""}">${code}</a>`;
    },
    // The model writes text. HTML in it is something it wants to show.
    html: ({ text }) => escapeHtml(text),
    // Loading a picture from elsewhere could send out what is in its address.
    image: ({ href, text }) => `<a href="${escapeHtml(href)}">${escapeHtml(text || href)}</a>`,
  },
});

const ALLOWED = {
  ALLOWED_TAGS: [
    ...["a", "b", "blockquote", "br", "button", "code", "del", "div", "em", "h1", "h2", "h3"],
    ...["h4", "h5", "h6", "hr", "input", "li", "ol", "p", "pre", "span", "strong", "table"],
    ...["tbody", "td", "th", "thead", "tr", "ul"],
  ],
  ALLOWED_ATTR: ["href", "class", "type", "checked", "disabled", "start", "align", "data-copy", "data-file", "data-line"],
};

export function openUrl(url: string) {
  void attempt(() => call("app/open_url", { url }));
}

function click(event: MouseEvent) {
  const target = event.target as HTMLElement;
  if (target.closest("[data-copy]")) {
    void copy(target.closest(".code")?.querySelector("code")?.textContent ?? "");
  }
  const link = target.closest("a");
  if (!link) return;
  event.preventDefault();
  const { file, line } = link.dataset;
  if (file) return void openFile(file, Number(line) || undefined);
  const href = link.getAttribute("href") ?? "";
  if (/^https?:\/\//i.test(href)) openUrl(href);
  else if (href && !/^[a-z]+:/i.test(href)) {
    const target = decodeURI(href).replace(/^\.\//, "");
    const at = /(?:#L|:)(\d+)/.exec(target)?.[1];
    void openFile(target.replace(/#.*$|:\d+$/, ""), Number(at) || undefined);
  }
}

export const Markdown = memo(function Markdown({ text }: { text: string }) {
  const html = useMemo(
    () => DOMPurify.sanitize(marked.parse(text, { async: false }), ALLOWED),
    [text],
  );
  return <div className="markdown" onClick={click} dangerouslySetInnerHTML={{ __html: html }} />;
});
