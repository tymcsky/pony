// Turns the edits of a session into one change for each file.
import { countLines, type DiffLine, parseDiff, splitFiles } from "./diff";
import type { Entry, ToolEntry } from "./session";

export interface EditedFile {
  path: string;
  status: "added" | "modified";
  patch: string;
  added: number;
  removed: number;
}

interface Line {
  kind: "context" | "added" | "removed";
  text: string;
  /** Whether the file ends here without a line end. */
  unfinished: boolean;
}

/** What is known of a file: lines that some diff has shown, and how many lie between them. */
type Part = Line | { kind: "gap"; length: number };

/** How many unchanged lines a diff shows around a change. */
const AROUND = 3;

export function editsOf(entries: Entry[]): ToolEntry[] {
  return entries.filter((entry): entry is Entry & ToolEntry => entry.kind === "tool" && !!entry.diff && entry.status === "succeeded");
}

/** One change for each file, in the order in which the edits first touched them. */
export function editedFiles(edits: Pick<ToolEntry, "input" | "diff">[]): EditedFile[] {
  const files = new Map<string, string[]>();
  for (const { input, diff } of edits) {
    if (!diff) continue;
    for (const [path, patch] of patchesOf(diff, String(input?.path))) files.set(path, [...(files.get(path) ?? []), patch]);
  }
  return [...files].flatMap(([path, patches]) => {
    const patch = combine(patches);
    // Later edits can undo all that the earlier ones did.
    if (!patch) return [];
    return [{ path, status: creates(patches[0]!) ? "added" : "modified", patch, ...countLines(patch) } as const];
  });
}

/** The diff for each file of an edit. A rename or a move changes several at once. */
function patchesOf(diff: string, path: string): [string, string][] {
  const files = splitFiles(diff, path);
  if (files.length < 2) return [[pathOf(diff) ?? path, diff]];
  return files.map((file) => {
    const before = file.patch.startsWith("@@ -0,0 ") ? "/dev/null" : file.path;
    return [file.path, `--- ${before}\n+++ ${file.path}\n${file.patch}`];
  });
}

/** The model can write the same path in several ways, but the header of the diff is always the same. */
function pathOf(patch: string): string | undefined {
  return /^--- .*\n\+\+\+ (.+)\n/.exec(patch)?.[1];
}

const creates = (patch: string) => patch.startsWith("--- /dev/null\n");

/** Joins the diffs of one file, oldest first, into one that goes from its first to its last version. */
export function combine(patches: string[]): string {
  if (patches.length === 1) return patches[0]!;
  let versions: Part[][] = [];
  for (const patch of patches) {
    const last = versions.at(-1);
    const next = last && !creates(patch) ? apply(last, patch) : null;
    if (next) {
      versions[versions.length - 1] = next;
      continue;
    }
    // Pony made this file, and it was deleted and made again. Only the new one counts.
    if (creates(patch) && creates(patches[0]!)) versions = [];
    // Something else changed the file in between, such as a command. What follows is shown on its own.
    const fresh = apply([{ kind: "gap", length: Infinity }], patch);
    if (fresh) versions.push(fresh);
  }
  return versions.map((parts) => toPatch(settle(parts))).join("");
}

function linesOf(lines: DiffLine[]): Line[] {
  const result: Line[] = [];
  for (const { kind, text } of lines) {
    if (kind !== "note") result.push({ kind, text, unfinished: false });
    else if (result.length > 0) result.at(-1)!.unfinished = true;
  }
  return result;
}

/** Applies a diff to what is known of a file. Gives null if the diff belongs to another version of it. */
function apply(parts: Part[], patch: string): Part[] | null {
  const rest = parts.toReversed();
  const done: Part[] = [];
  // The numbers of the next line, before and after this diff.
  let old = 1;
  let now = 1;

  /** Moves on over lines that this diff leaves alone. */
  const skip = (count: number): boolean => {
    while (count > 0) {
      const part = rest.pop();
      if (!part) return false;
      const length = part.kind === "gap" ? Math.min(part.length, count) : part.kind === "removed" ? 0 : 1;
      done.push(part.kind === "gap" ? { kind: "gap", length } : part);
      if (part.kind === "gap" && part.length > length) rest.push({ kind: "gap", length: part.length - length });
      count -= length;
      old += length;
      now += length;
    }
    return true;
  };

  /** Takes the next line of the file, which has to be the one that the diff shows. */
  const take = (line: Line): boolean => {
    while (rest.at(-1)?.kind === "removed") done.push(rest.pop()!);
    const part = rest.pop();
    if (!part || (part.kind !== "gap" && part.text !== line.text)) return false;
    if (part.kind === "gap") {
      if (part.length > 1) rest.push({ kind: "gap", length: part.length - 1 });
      done.push(line);
    } else if (line.kind === "context") done.push(part);
    // A line that an earlier edit added was never in the first version, so it leaves no trace.
    else if (part.kind === "context") done.push({ ...part, kind: "removed" });
    return true;
  };

  for (const hunk of parseDiff(patch)) {
    const first = hunk.lines[0];
    if (!first) continue;
    if (!skip(first.old !== undefined ? first.old - old : (first.new ?? now) - now)) return null;
    for (const line of linesOf(hunk.lines)) {
      if (line.kind === "added") done.push(line);
      else if (!take(line)) return null;
      if (line.kind !== "added") old++;
      if (line.kind !== "removed") now++;
    }
  }
  return [...done, ...rest.reverse()];
}

/** Puts removed lines before the added ones, and drops changes that a later edit took back. */
function settle(parts: Part[]): Part[] {
  const result: Part[] = [];
  let removed: Line[] = [];
  let added: Line[] = [];
  const same = (a?: Line, b?: Line) => !!a && !!b && a.text === b.text && a.unfinished === b.unfinished;
  const unchanged = (lines: Line[]) => lines.map((line) => ({ ...line, kind: "context" }) as const);
  const flush = () => {
    let start = 0;
    while (same(removed[start], added[start])) start++;
    let end = 0;
    const most = Math.min(removed.length, added.length) - start;
    while (end < most && same(removed.at(-1 - end), added.at(-1 - end))) end++;
    result.push(
      ...unchanged(added.slice(0, start)),
      ...removed.slice(start, removed.length - end),
      ...added.slice(start, added.length - end),
      ...unchanged(added.slice(added.length - end)),
    );
    removed = [];
    added = [];
  };
  for (const part of parts) {
    if (part.kind === "removed") removed.push(part);
    else if (part.kind === "added") added.push(part);
    else {
      flush();
      result.push(part);
    }
  }
  flush();
  return result;
}

/** How far each part is behind the last change, with nothing unknown in between. */
function distances(parts: Part[]): number[] {
  let distance = Infinity;
  return parts.map(({ kind }) => (distance = kind === "gap" ? Infinity : kind === "context" ? distance + 1 : 0));
}

function toPatch(parts: Part[]): string {
  const behind = distances(parts);
  const ahead = distances(parts.toReversed()).reverse();
  const hunks: { old: number; now: number; lines: Line[] }[] = [];
  let old = 1;
  let now = 1;
  let open = false;
  parts.forEach((part, index) => {
    const shown = part.kind !== "gap" && Math.min(behind[index]!, ahead[index]!) <= AROUND;
    if (shown && !open) hunks.push({ old, now, lines: [] });
    if (shown) hunks.at(-1)!.lines.push(part);
    open = shown;
    const length = part.kind === "gap" ? part.length : 1;
    if (part.kind !== "added") old += length;
    if (part.kind !== "removed") now += length;
  });
  return hunks.map(({ old, now, lines }) => hunkText(old, now, lines)).join("");
}

const SIGNS = { context: " ", added: "+", removed: "-" };

function hunkText(old: number, now: number, lines: Line[]): string {
  const range = (start: number, without: Line["kind"]) => {
    const count = lines.filter(({ kind }) => kind !== without).length;
    // A side without lines names the one before.
    return `${count === 0 ? start - 1 : start},${count}`;
  };
  const text = lines.map((line) => `${SIGNS[line.kind]}${line.text}\n${line.unfinished ? "\\ No newline at end of file\n" : ""}`);
  return `@@ -${range(old, "added")} +${range(now, "removed")} @@\n${text.join("")}`;
}
