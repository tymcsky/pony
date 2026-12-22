import { expect, test } from "vitest";
import { commentsMessage, countLines, parseDiff, splitFiles } from "./diff";

test("lines get the numbers of both files", () => {
  const [first, second] = parseDiff(
    "--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@ fn main\n a\n--- b\n+++ c\n d\n@@ -9 +9,0 @@\n-x\n\\ No newline at end of file\n",
  );
  expect(first).toEqual({
    header: "fn main",
    lines: [
      { kind: "context", text: "a", old: 1, new: 1 },
      { kind: "removed", text: "-- b", old: 2 },
      { kind: "added", text: "++ c", new: 2 },
      { kind: "context", text: "d", old: 3, new: 3 },
    ],
  });
  expect(second?.lines).toEqual([
    { kind: "removed", text: "x", old: 9 },
    { kind: "note", text: "No newline at end of file" },
  ]);
});

test("changed lines are counted", () => {
  expect(countLines("@@ -1 +1,2 @@\n-a\n+b\n+c")).toEqual({ added: 2, removed: 1 });
});

test("code in a comment cannot end its fence", () => {
  const comment = { id: "1", path: "a.md", line: 3, removed: false, code: "```js", text: "Why?" };
  expect(commentsMessage([comment])).toContain("a.md, line 3:\n````\n```js\n````\nWhy?");
});

test("a diff over several files is taken apart", () => {
  const patch = [
    "diff --git a/a.sql b/a.sql",
    "index 1..2 100644",
    "--- a/a.sql",
    "+++ b/a.sql",
    "@@ -1,2 +1 @@",
    "--- a comment",
    " x",
    "diff --git a/old.ts b/old.ts",
    "--- a/old.ts",
    "+++ /dev/null",
    "@@ -1 +0,0 @@",
    "-gone",
    "\\ No newline at end of file",
    "",
  ].join("\n");
  expect(splitFiles(patch, "")).toEqual([
    { path: "a.sql", patch: "@@ -1,2 +1 @@\n--- a comment\n x\n" },
    { path: "old.ts", patch: "@@ -1 +0,0 @@\n-gone\n\\ No newline at end of file\n" },
  ]);
  expect(splitFiles("@@ -1 +1 @@\n-a\n+b\n", "x.ts")).toEqual([{ path: "x.ts", patch: "@@ -1 +1 @@\n-a\n+b\n" }]);
});
