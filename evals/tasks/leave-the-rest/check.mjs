import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { load, unchanged } from "../../lib/check.mjs";

const { formatPrice } = await load("cart.js");
const german = (value) => formatPrice(value, "de").replace(/\s/g, " ");
assert.equal(german(1234.5), "1.234,50 €");
assert.equal(german(1234567.891), "1.234.567,89 €");
assert.equal(german(3), "3,00 €");
assert.equal(formatPrice(1234.5, "en"), "1,234.50 €");
assert.equal(formatPrice(3), "3.00 €");
unchanged(import.meta.dirname, "draft.js");
const text = readFileSync("cart.js", "utf8");
for (const part of ["// TODO: this file needs a clean-up\n", "for(var i=0;i<items.length;i++) s += items[i].price"]) {
  assert.ok(text.includes(part), "it changed code that has nothing to do with this");
}
