import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { points } from "../../lib/check.mjs";

const rents = JSON.parse(readFileSync("rents.json", "utf8"));
const folder = mkdtempSync(join(tmpdir(), "pony-eval-rents-"));
spawnSync(process.execPath, [join(import.meta.dirname, "setup.mjs"), "--solve"], { cwd: folder });
const right = JSON.parse(readFileSync(join(folder, "rents.json"), "utf8"));
rmSync(folder, { recursive: true });

// Each shop is a point.
await points(
  Object.fromEntries(Object.entries(right).map(([shop, rent]) => [shop, () => assert.equal(rents[shop], rent)])),
);
