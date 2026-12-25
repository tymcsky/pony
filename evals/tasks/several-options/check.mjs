import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { node } from "../../lib/check.mjs";

writeFileSync("check.txt", "a b A\n\na b A\nb\n");
const count = (...args) => node("count.js", ...args).stdout.trim();
assert.equal(count("check.txt"), "7");
assert.equal(count("--lines", "check.txt"), "4");
assert.equal(count("check.txt", "--unique"), "3");
assert.equal(count("--unique", "check.txt", "--ignore-case"), "2");
assert.equal(count("--lines", "--unique", "check.txt"), "3");
assert.deepEqual(JSON.parse(count("check.txt", "--json", "--lines")), { count: 4 });
const wrong = node("count.js", "--other", "check.txt");
assert.equal(wrong.status, 2);
assert.notEqual(wrong.stderr.trim(), "");
