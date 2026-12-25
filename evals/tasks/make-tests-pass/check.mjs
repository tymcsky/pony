import assert from "node:assert/strict";
import { load, unchanged } from "../../lib/check.mjs";

unchanged(import.meta.dirname, "test/duration.test.js");
const { duration, seconds } = await load("src/duration.js");
assert.equal(seconds("1h30m"), 5400);
assert.equal(seconds("10m5s"), 605);
assert.equal(seconds("120m"), 7200);
assert.throws(() => seconds("soon"), RangeError);
assert.throws(() => seconds("5m and more"), RangeError);
assert.throws(() => seconds("x5m"), RangeError);
for (const [total, text] of [[5400, "1h30m"], [59, "59s"], [0, "0s"], [3599, "59m59s"], [7322, "2h2m2s"]]) {
  assert.equal(duration(total), text);
}
