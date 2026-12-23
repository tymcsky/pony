import { ClipboardPaste, Copy, ExternalLink, FileText, FolderOpen, Link, MessageSquarePlus, Scissors, TextSelect } from "lucide-react";
import { type MouseEvent as ReactMouseEvent, useEffect } from "react";
import { isPhone } from "../platform";
import { create } from "zustand";
import { attempt, call, copy, emptyDraft, NEW, openFile, setDraft, shownFolder, toast, useStore } from "../store";
import { openUrl } from "./Markdown";
import { type MenuItem, MenuList } from "./parts";

const useMenu = create<{ at: { x: number; y: number; items: MenuItem[] } | null }>(() => ({ at: null }));

/** Shows a menu where the user clicked, instead of the one of the browser. */
export function showMenu(event: MouseEvent | ReactMouseEvent, items: MenuItem[]) {
  event.preventDefault();
  const { clientX: x, clientY: y } = event;
  if (items.length > 0) useMenu.setState({ at: { x, y, items } });
}

/** The menu for a right click. Parts of the page can bring their own with `showMenu`. */
export function ContextMenu() {
  const { at } = useMenu();
  useEffect(() => {
    // A phone has its own way to select and copy.
    if (isPhone) return;
    const show = (event: MouseEvent) => {
      if (!event.defaultPrevented) showMenu(event, itemsFor(event.target as Element));
    };
    document.addEventListener("contextmenu", show);
    return () => document.removeEventListener("contextmenu", show);
  }, []);
  if (!at) return null;
  const height = at.items.length * 34 + 12;
  return (
    <MenuList
      key={`${at.x} ${at.y}`}
      label="Menu"
      className="at-pointer"
      style={{ left: Math.max(4, Math.min(at.x, window.innerWidth - 240)), top: Math.max(4, Math.min(at.y, window.innerHeight - height)) }}
      onClose={() => useMenu.setState({ at: null })}
      items={at.items}
    />
  );
}

function itemsFor(target: Element): MenuItem[] {
  const field = target.closest<HTMLInputElement | HTMLTextAreaElement>("textarea, input:not([type=file])");
  if (field) return fieldItems(field);
  const groups: MenuItem[][] = [];
  const selected = getSelection()?.toString() ?? "";
  if (selected.trim()) groups.push([{ label: "Copy", icon: <Copy size={15} />, onPick: () => void copy(selected) }]);
  const path = target.closest<HTMLElement>("[data-file]")?.dataset.file;
  if (path) groups.push(fileItems(path));
  const url = target.closest("a")?.getAttribute("href") ?? "";
  if (/^https?:/i.test(url))
    groups.push([
      { label: "Open in your browser", icon: <ExternalLink size={15} />, onPick: () => openUrl(url) },
      { label: "Copy the address", icon: <Link size={15} />, onPick: () => void copy(url) },
    ]);
  return groups.flatMap((group, index) => (index > 0 ? ["line" as const, ...group] : group));
}

function fieldItems(field: HTMLInputElement | HTMLTextAreaElement): MenuItem[] {
  const selected = field.value.slice(field.selectionStart ?? 0, field.selectionEnd ?? 0);
  const icon = { size: 15 };
  // This way the change can be undone, and React hears of it.
  const insert = (text: string) => {
    field.focus();
    document.execCommand(text ? "insertText" : "delete", false, text);
  };
  return [
    {
      label: "Cut",
      icon: <Scissors {...icon} />,
      disabled: !selected,
      onPick: () => void copy(selected).then((done) => done && insert("")),
    },
    { label: "Copy", icon: <Copy {...icon} />, disabled: !selected, onPick: () => void copy(selected) },
    { label: "Paste", icon: <ClipboardPaste {...icon} />, onPick: () => void paste(field, insert) },
    {
      label: "Select all",
      icon: <TextSelect {...icon} />,
      disabled: !field.value,
      onPick: () => {
        field.focus();
        field.select();
      },
    },
  ];
}

async function paste(field: HTMLElement, insert: (text: string) => void) {
  try {
    const data = new DataTransfer();
    for (const item of await navigator.clipboard.read()) {
      const type = item.types.find((one) => one.startsWith("image/"));
      if (type) data.items.add(new File([await item.getType(type)], "picture", { type }));
    }
    const text = await navigator.clipboard.readText();
    if (text) insert(text);
    // The prompt box takes pictures as if they came from the keyboard.
    else if (data.files.length > 0) field.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  } catch {
    toast("The clipboard cannot be used right now.", true);
  }
}

function fileItems(path: string): MenuItem[] {
  const { active, sessions, folder, drafts } = useStore.getState();
  const cwd = shownFolder({ active, sessions, folder }) ?? "";
  const separator = cwd.includes("\\") ? "\\" : "/";
  const isWhole = /^(?:[a-z]:)?[\\/]/i.test(path);
  const whole = isWhole ? path : `${cwd}${separator}${path.replace(/\//g, separator)}`;
  return [
    { label: "Open", icon: <FileText size={15} />, onPick: () => void openFile(path) },
    {
      label: "Add to the message",
      icon: <MessageSquarePlus size={15} />,
      onPick: () => {
        const { text } = drafts[active ?? NEW] ?? emptyDraft;
        setDraft(active ?? NEW, { text: `${text}${text && !/\s$/.test(text) ? " " : ""}${path} ` });
        document.getElementById("prompt")?.focus();
      },
    },
    {
      label: "Show in its folder",
      icon: <FolderOpen size={15} />,
      onPick: () => void attempt(() => call("app/reveal", { cwd, path })),
    },
    { label: "Copy the path", icon: <Copy size={15} />, onPick: () => void copy(path) },
    { label: "Copy the whole path", icon: <Copy size={15} />, onPick: () => void copy(whole) },
  ];
}
