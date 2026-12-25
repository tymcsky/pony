import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

// Four requests of 5000, and pauses of 250, 500 and 1000.
assert.equal(readFileSync("answer.txt", "utf8").trim(), "21750");
