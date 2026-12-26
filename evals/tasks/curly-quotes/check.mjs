import assert from "node:assert/strict";
import { load } from "../../lib/check.mjs";

const { texts } = await load("texts.js");
assert.equal(texts.early, "“We’re not open yet – come back at nine”");
assert.match(texts.late, /^“?We’re closed – come back tomorrow”?$/);
assert.equal(texts.open, "“It’s open – come in”");
