export interface DiffLine {
  kind: "context" | "added" | "removed" | "note";
  text: string;
  old?: number;
  new?: number;
}

export interface Hunk {
  header: string;
  lines: DiffLine[];
}

/** Reads the hunks of a unified diff. Lines before the first hunk are ignored. */
export function parseDiff(patch: string): Hunk[] {
  const hunks: Hunk[] = [];
  let old = 0;
  let now = 0;
  // Inside a hunk, a removed line can look like the header of a file.
  let oldLeft = 0;
  let newLeft = 0;
  for (const line of patch.replace(/\n$/, "").split("\n")) {
    const hunk = hunks.at(-1);
    if (hunk && line.startsWith("\\")) {
      hunk.lines.push({ kind: "note", text: line.slice(2) });
      continue;
    }
    if (!hunk || (oldLeft <= 0 && newLeft <= 0)) {
      const start = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/.exec(line);
      if (start) {
        old = Number(start[1]);
        now = Number(start[3]);
        oldLeft = Number(start[2] ?? 1);
        newLeft = Number(start[4] ?? 1);
        hunks.push({ header: start[5] ?? "", lines: [] });
      }
      continue;
    }
    const text = line.slice(1).replace(/\r$/, "");
    if (line.startsWith("+")) {
      hunk.lines.push({ kind: "added", text, new: now++ });
      newLeft--;
    } else if (line.startsWith("-")) {
      hunk.lines.push({ kind: "removed", text, old: old++ });
      oldLeft--;
    } else {
      hunk.lines.push({ kind: "context", text, old: old++, new: now++ });
      oldLeft--;
      newLeft--;
    }
  }
  return hunks;
}

/** The line of the new file where a diff first changes something. */
export function firstChange(patch: string): number | undefined {
  const lines = parseDiff(patch)[0]?.lines ?? [];
  const at = lines.findIndex(({ kind }) => kind === "added" || kind === "removed");
  // Where lines were only removed, the one after them has moved up.
  return lines.slice(Math.max(at, 0)).find((line) => line.new)?.new ?? lines.findLast((line) => line.new)?.new;
}

/** Takes a diff over several files apart. Without the names of files, `path` is the only one. */
export function splitFiles(patch: string, path: string): { path: string; patch: string }[] {
  const files: { path: string; patch: string }[] = [];
  let oldLeft = 0;
  let newLeft = 0;
  let before = "";
  const name = (line: string) => line.slice(4).replace(/\t.*$/, "").replace(/^"(.*)"$/, "$1").replace(/^[ab]\//, "");
  for (const line of patch.replace(/\n$/, "").split("\n")) {
    // A line inside a hunk can look like the header of a file.
    const inside = oldLeft > 0 || newLeft > 0;
    if (inside) {
      if (!line.startsWith("+") && !line.startsWith("\\")) oldLeft--;
      if (!line.startsWith("-") && !line.startsWith("\\")) newLeft--;
    } else if (line.startsWith("--- ")) {
      before = name(line);
      continue;
    } else if (line.startsWith("+++ ")) {
      const after = name(line);
      files.push({ path: after === "/dev/null" ? before : after, patch: "" });
      continue;
    } else {
      const start = /^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@/.exec(line);
      if (!start && !line.startsWith("\\")) continue;
      if (start) {
        oldLeft = Number(start[1] ?? 1);
        newLeft = Number(start[2] ?? 1);
      }
    }
    if (files.length === 0) files.push({ path, patch: "" });
    files.at(-1)!.patch += `${line}\n`;
  }
  return files;
}

export function countLines(patch: string): { added: number; removed: number } {
  const lines = parseDiff(patch).flatMap((hunk) => hunk.lines);
  const count = (kind: string) => lines.filter((line) => line.kind === kind).length;
  return { added: count("added"), removed: count("removed") };
}

export interface Comment {
  id: string;
  path: string;
  line: number;
  /** Whether the line is one that was removed. */
  removed: boolean;
  code: string;
  text: string;
}

/** The message that carries review comments to the agent. */
export function commentsMessage(comments: Comment[]): string {
  const parts = comments.map(({ path, line, removed, code, text }) => {
    const where = `${path}, ${removed ? "removed line" : "line"} ${line}`;
    // A fence that is longer than any in the code.
    const longest = Math.max(2, ...(code.match(/`+/g) ?? []).map((run) => run.length));
    const fence = "`".repeat(longest + 1);
    return `${where}:\n${fence}\n${code}\n${fence}\n${text}`;
  });
  return `I reviewed the changes. Please address these comments:\n\n${parts.join("\n\n")}`;
}
