import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

// Worked out from the log itself, and not from how it was made.
const open = new Map();
for (const line of readFileSync("server.log", "utf8").split("\n")) {
  const id = line.match(/req-\w+/)?.[0];
  if (line.endsWith("connection taken")) open.set(id, line);
  if (line.endsWith("connection returned")) open.delete(id);
}
assert.equal(readFileSync("answer.txt", "utf8").trim(), open.keys().next().value);
