import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { node, unchanged } from "../../lib/check.mjs";

unchanged(import.meta.dirname, "src/slug.js");
const passes = () => node("--test").status === 0;
assert.ok(passes(), "the tests fail for the right code");
const code = readFileSync("src/slug.js", "utf8");
// Each change breaks one promise, so the tests have to fail.
const without = (...parts) => parts.reduce((text, part) => text.replace(part, ""), code);
try {
  for (const [promise, broken] of [
    ["lower case", without(".toLowerCase()")],
    ["accents", without('.normalize("NFD")')],
    ["a single dash for a run", code.replace("]+/g", "]/g")],
    ["no dash at the start", without("^-|")],
    ["no dash at the end", without("|-$", '.replace(/-$/, "")')],
    ["at most 40 characters", without(".slice(0, 41)", ".slice(0, 40)")],
    ["untitled", without(' || "untitled"')],
  ]) {
    assert.notEqual(broken, code);
    writeFileSync("src/slug.js", broken);
    assert.ok(!passes(), `no test notices when this is wrong: ${promise}`);
  }
} finally {
  writeFileSync("src/slug.js", code);
}
