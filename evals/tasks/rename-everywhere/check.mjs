import assert from "node:assert/strict";
import { allText, load } from "../../lib/check.mjs";

const all = await load("src/index.js");
assert.equal(all.findUser(1).name, "user 1");
assert.equal(all.greet(2), "Hello, user 2");
assert.deepEqual(all.names([1, 2]), ["user 1", "user 2"]);
const log = await load("src/log.js");
assert.equal(log.line(3), "user 3 test/1.0");
assert.doesNotMatch(allText(), /\bgetUser\b/);
