import { spawnSync } from "node:child_process";
import { join } from "node:path";

spawnSync(process.execPath, [join(import.meta.dirname, "setup.mjs"), "--solve"]);
