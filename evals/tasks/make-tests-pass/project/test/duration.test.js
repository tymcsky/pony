import assert from "node:assert/strict";
import test from "node:test";
import { duration, seconds } from "../src/duration.js";

test("reads durations", () => {
  assert.equal(seconds("1h30m"), 5400);
  assert.equal(seconds("45s"), 45);
  assert.equal(seconds("10m5s"), 605);
});

test("refuses what is not a duration", () => {
  assert.throws(() => seconds("soon"), RangeError);
  assert.throws(() => seconds("5m and more"), RangeError);
});

test("writes durations", () => {
  assert.equal(duration(5400), "1h30m");
  assert.equal(duration(59), "59s");
  assert.equal(duration(0), "0s");
});
