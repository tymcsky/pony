import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { load, node } from "../../lib/check.mjs";

const { mean, median } = await load("index.js");
const list = [10, 9, 1];
assert.equal(median(list), 9);
assert.deepEqual(list, [10, 9, 1]);
assert.equal(median([4, 1, 3, 2]), 2.5);
assert.equal(median([]), null);
assert.equal(mean([1, 3]), 2);
assert.ok(existsSync("src/median.js"), "the function has no file of its own");
assert.match(readFileSync("test/median.test.js", "utf8"), /node:test/);
assert.equal(node("--test").status, 0, "the tests fail");
const [, unreleased] = readFileSync("CHANGELOG.md", "utf8").split(/^## .*$/m);
assert.match(unreleased, /median/);
