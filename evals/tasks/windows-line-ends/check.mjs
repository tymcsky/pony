import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const expected = [
  "[client]", "port=8000", "timeout=10", "",
  "[server]", "port=9000", "timeout=30", "retries=3", "name=main", "",
];
assert.equal(readFileSync("app.ini", "utf8"), expected.join("\r\n"));
