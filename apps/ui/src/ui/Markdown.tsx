import DOMPurify from "dompurify";
import { Marked } from "marked";
import { memo, type MouseEvent, useMemo } from "react";
import { attempt, call, showFile, toast } from "../store";
import { escapeHtml, highlight } from "./highlight";

const marked = new Marked({
  gfm: true,
  renderer: {
    code({ text, lang }) {
      const language = lang?.split(/[\s,{]/)[0]?.toLowerCase();
      return `<div class="code"><button type="button" data-copy>Copy</button><pre><code>${highlight(text, language)}</code></pre></div>`;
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
  ALLOWED_ATTR: ["href", "class", "type", "checked", "disabled", "start", "align", "data-copy"],
};

export function openUrl(url: string) {
  void attempt(() => call("app/open_url", { url }));
}

export async function copy(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    toast("Copied.");
  } catch {
    toast("The clipboard cannot be used right now.", true);
  }
}

function click(event: MouseEvent) {
  const target = event.target as HTMLElement;
  if (target.closest("[data-copy]")) {
    void copy(target.closest(".code")?.querySelector("code")?.textContent ?? "");
  }
  const link = target.closest("a");
  if (!link) return;
  event.preventDefault();
  const href = link.getAttribute("href") ?? "";
  if (/^https?:\/\//i.test(href)) openUrl(href);
  else if (href && !/^[a-z]+:/i.test(href)) showFile(href.replace(/^\.\//, "").replace(/#.*$|:\d+$/, ""));
}

export const Markdown = memo(function Markdown({ text }: { text: string }) {
  const html = useMemo(
    () => DOMPurify.sanitize(marked.parse(text, { async: false }), ALLOWED),
    [text],
  );
  return <div className="markdown" onClick={click} dangerouslySetInnerHTML={{ __html: html }} />;
});
