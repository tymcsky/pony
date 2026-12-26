import { expect, test } from "vitest";
import { combine, editedFiles, editsOf } from "./edits";
import type { Entry } from "./session";

const edit = (path: string, patch: string, before = path) => ({ input: { path }, diff: `--- ${before}\n+++ ${path}\n${patch}` });
const text = (...lines: string[]) => lines.map((line) => `${line}\n`).join("");

test("each file has one entry, however its path was written", () => {
  const first = edit("a.ts", text("@@ -1,2 +1,2 @@", "-one", "+ONE", " two"));
  const other = edit("b.ts", text("@@ -0,0 +1 @@", "+new"), "/dev/null");
  const second = { ...edit("a.ts", text("@@ -40,2 +40,3 @@", " x", "+between", " y")), input: { path: "C:\\work\\a.ts" } };
  expect(editedFiles([first, other, second])).toEqual([
    {
      path: "a.ts",
      status: "modified",
      patch: text("@@ -1,2 +1,2 @@", "-one", "+ONE", " two", "@@ -40,2 +40,3 @@", " x", "+between", " y"),
      added: 2,
      removed: 1,
    },
    { path: "b.ts", status: "added", patch: other.diff, added: 1, removed: 0 },
  ]);
});

test("a rename has a change for each of its files", () => {
  const first = edit("a.ts", text("@@ -1 +1 @@", "-old", "+x"));
  const both = [edit("a.ts", text("@@ -1 +1 @@", "-x", "+y")), edit("b.md", text("@@ -3 +3 @@", "-x", "+y"))];
  const rename = { input: { old_name: "x", new_name: "y" }, diff: both.map(({ diff }) => diff).join("") };
  expect(editedFiles([first, rename])).toMatchObject([
    { path: "a.ts", patch: text("@@ -1,1 +1,1 @@", "-old", "+y"), added: 1, removed: 1 },
    { path: "b.md", status: "modified", added: 1, removed: 1 },
  ]);
});

test("a file that a move made is new", () => {
  const moved = [edit("a.ts", text("@@ -1,2 +1 @@", " x", "-f")), edit("b.ts", text("@@ -0,0 +1 @@", "+f"), "/dev/null")];
  const move = { input: { from: "a.ts", to: "b.ts" }, diff: moved.map(({ diff }) => diff).join("") };
  expect(editedFiles([move]).map(({ path, status }) => [path, status])).toEqual([
    ["a.ts", "modified"],
    ["b.ts", "added"],
  ]);
});

test("a line that changed twice shows its first and its last version", () => {
  const patches = [text("@@ -5,3 +5,3 @@", " a", "-b", "+c", " d"), text("@@ -5,3 +5,4 @@", " a", "-c", "+e", "+f", " d")];
  expect(combine(patches)).toBe(text("@@ -5,3 +5,4 @@", " a", "-b", "+e", "+f", " d"));
});

test("later edits further up move the lines of earlier ones", () => {
  const patches = [text("@@ -20,2 +20,2 @@", " a", "-b", "+c"), text("@@ -2,2 +2,4 @@", " x", "+1", "+2", " y")];
  expect(combine(patches)).toBe(text("@@ -2,2 +2,4 @@", " x", "+1", "+2", " y", "@@ -20,2 +22,2 @@", " a", "-b", "+c"));
});

test("a new file that is edited is still all new", () => {
  const made = edit("a.ts", text("@@ -0,0 +1,2 @@", "+one", "+two"), "/dev/null");
  const changed = edit("a.ts", text("@@ -1,2 +1,2 @@", " one", "-two", "+three"));
  expect(editedFiles([made, changed])).toEqual([
    { path: "a.ts", status: "added", patch: text("@@ -0,0 +1,2 @@", "+one", "+three"), added: 2, removed: 0 },
  ]);
  // It was deleted in between.
  expect(editedFiles([made, made])[0]).toMatchObject({ patch: text("@@ -0,0 +1,2 @@", "+one", "+two"), added: 2 });
});

test("a file whose edits were all taken back is not listed", () => {
  const there = edit("a.ts", text("@@ -1,2 +1,2 @@", "-a", "+b", " c"));
  const back = edit("a.ts", text("@@ -1,2 +1,2 @@", "-b", "+a", " c"));
  expect(editedFiles([there, back])).toEqual([]);
});

test("an edit after the file changed elsewhere is kept as it is", () => {
  const patches = [text("@@ -1,2 +1,2 @@", "-a", "+b", " c"), text("@@ -1,2 +1,2 @@", "-something else", "+d", " c")];
  expect(combine(patches)).toBe(text("@@ -1,2 +1,2 @@", "-a", "+b", " c", "@@ -1,2 +1,2 @@", "-something else", "+d", " c"));
});

test("a missing line end is shown", () => {
  const none = "\\ No newline at end of file";
  const patches = [text("@@ -1 +1 @@", "-a", none, "+b", none), text("@@ -1 +1,2 @@", "-b", none, "+b", "+c")];
  expect(combine(patches)).toBe(text("@@ -1,1 +1,2 @@", "-a", none, "+b", "+c"));
});

test("only edits that worked count", () => {
  const tool = { id: "1", kind: "tool", tool: "edit_file", title: "", input: {}, output: "", startedAt: 0 } as const;
  const entries: Entry[] = [
    { ...tool, status: "succeeded", diff: "x" },
    { ...tool, status: "failed", diff: "x" },
    { ...tool, status: "succeeded" },
    { id: "2", kind: "text", text: "", streaming: false },
  ];
  expect(editsOf(entries)).toEqual([entries[0]]);
});
