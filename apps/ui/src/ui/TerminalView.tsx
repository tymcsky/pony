import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Terminal as Xterm } from "@xterm/xterm";
import { useEffect, useRef } from "react";
import { call, copy, type Terminal, terminalOutput, toast } from "../store";
import { showMenu } from "./ContextMenu";
import { openUrl } from "./Markdown";

const color = (name: string) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();

const theme = () => ({
  background: color("--surface"),
  foreground: color("--ink"),
  cursor: color("--ribbon"),
  cursorAccent: color("--surface"),
  selectionBackground: color("--selected"),
  black: color("--term-black"),
  red: color("--removed"),
  green: color("--added"),
  yellow: color("--straw-ink"),
  blue: color("--ribbon"),
  magenta: color("--code-keyword"),
  cyan: color("--code-type"),
  white: color("--ink-2"),
  brightBlack: color("--ink-3"),
  brightRed: color("--removed"),
  brightGreen: color("--added"),
  brightYellow: color("--straw-ink"),
  brightBlue: color("--ribbon"),
  brightMagenta: color("--code-keyword"),
  brightCyan: color("--code-type"),
  brightWhite: color("--ink"),
});

/** Terminals that were on the screen before. */
const seen = new Set<string>();

export function TerminalView({ terminal }: { terminal: Terminal }) {
  const place = useRef<HTMLDivElement>(null);
  const id = terminal.terminal_id;
  useEffect(() => {
    const xterm = new Xterm({
      fontFamily: '"JetBrains Mono Variable", Consolas, monospace',
      fontSize: 13,
      theme: theme(),
      scrollback: 10_000,
      cursorBlink: !matchMedia("(prefers-reduced-motion: reduce)").matches,
    });
    const fit = new FitAddon();
    xterm.loadAddon(fit);
    xterm.loadAddon(new WebLinksAddon((_, url) => openUrl(url)));
    xterm.open(place.current!);
    let shown = -1;
    // Programs ask the terminal things, such as its colors. What it says to questions in old output
    // must not reach the shell again, as if the user had typed it.
    let replaying = seen.has(id);
    seen.add(id);
    const early: { text: string; end: number }[] = [];
    const print = ({ text, end }: { text: string; end: number }) => {
      if (end <= shown) return;
      shown = end;
      xterm.write(text);
    };
    const onEvent = (event: Event) => {
      const { detail } = event as CustomEvent;
      if (detail.type === "exited") xterm.write(`\r\n\x1b[2mEnded with exit code ${detail.code}.\x1b[0m\r\n`);
      else if (shown < 0) early.push(detail);
      else print(detail);
    };
    terminalOutput.addEventListener(id, onEvent);
    call("terminal/attach", { terminal_id: id }).then(
      ({ text, end }) => {
        xterm.write(text, () => (replaying = false));
        shown = end;
        early.forEach(print);
      },
      () => {
        replaying = false;
        shown = 0;
        early.forEach(print);
        if (terminal.ended !== undefined) xterm.write("\x1b[2mThis terminal has ended.\x1b[0m\r\n");
      },
    );
    const quiet = () => {};
    // One write after the other, because they could overtake each other on the way.
    let typed = "";
    let writing = false;
    const write = async () => {
      if (writing) return;
      writing = true;
      while (typed) {
        const text = typed;
        typed = "";
        await call("terminal/write", { terminal_id: id, text }).catch(quiet);
      }
      writing = false;
    };
    xterm.onData((text) => {
      if (replaying) return;
      typed += text;
      void write();
    });
    xterm.onResize(({ cols, rows }) => void call("terminal/resize", { terminal_id: id, cols, rows }).catch(quiet));
    const paste = () =>
      navigator.clipboard.readText().then(
        (text) => {
          xterm.focus();
          xterm.paste(text);
        },
        () => toast("The clipboard cannot be used right now.", true),
      );
    const menu = (event: MouseEvent) => {
      const selected = xterm.getSelection();
      showMenu(event, [
        { label: "Copy", disabled: !selected, onPick: () => void copy(selected) },
        { label: "Paste", onPick: () => void paste() },
        { label: "Clear", onPick: () => xterm.clear() },
      ]);
    };
    const area = place.current!;
    area.addEventListener("contextmenu", menu);
    xterm.attachCustomKeyEventHandler((event) => {
      if (event.type !== "keydown") return true;
      const ctrl = event.ctrlKey && !event.altKey;
      // Like Windows Terminal: Ctrl+C copies if something is selected, and stops the program if not.
      if (ctrl && event.code === "KeyC" && (event.shiftKey || xterm.hasSelection())) {
        void copy(xterm.getSelection());
        xterm.clearSelection();
        event.preventDefault();
        return false;
      }
      if (ctrl && event.code === "KeyV") {
        event.preventDefault();
        void paste();
        return false;
      }
      // The shortcuts of the app go on to it.
      return !(ctrl && ["Backquote", "Backslash"].includes(event.code));
    });
    const refit = () => place.current?.clientWidth && fit.fit();
    const observer = new ResizeObserver(refit);
    observer.observe(place.current!);
    // The size of a letter is only right once the font is there.
    void document.fonts.ready.then(refit);
    const recolor = new MutationObserver(() => {
      xterm.options.theme = theme();
    });
    recolor.observe(document.documentElement, { attributeFilter: ["data-theme"] });
    xterm.focus();
    return () => {
      area.removeEventListener("contextmenu", menu);
      observer.disconnect();
      recolor.disconnect();
      terminalOutput.removeEventListener(id, onEvent);
      xterm.dispose();
    };
  }, [id]);
  return <div className="terminal" ref={place} />;
}
