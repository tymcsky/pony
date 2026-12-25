import assert from "node:assert/strict";
import { load, node } from "../../lib/check.mjs";

const run = node("main.js");
assert.equal(run.status, 0, "it still hangs, or fails");
assert.equal(run.stdout.trim(), "A,B");
// The cache still forgets.
const { Cache } = await load("cache.js");
const cache = new Cache(20);
cache.set("a", 1);
assert.equal(cache.get("a"), 1);
await new Promise((resolve) => setTimeout(resolve, 200));
assert.equal(cache.get("a"), undefined);
