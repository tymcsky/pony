import assert from "node:assert/strict";
import { load } from "../../lib/check.mjs";

const { rules } = await load("src/rules.js");
assert.equal(rules.length, 676);
rules.forEach(({ country, rate, reduced }, index) => {
  assert.equal(rate, country === "NO" ? 0.25 : Number(`0.${10 + (index % 13)}`), country);
  assert.equal(reduced, index % 2 === 0, country);
});
