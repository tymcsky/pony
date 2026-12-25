// What the checks of the tasks share. A check runs in the folder that the agent worked in, and fails by
// throwing.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readdirSync, readFileSync, writeSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

/** How long one part of a check can take, in milliseconds. */
const PART_TIME = 5_000;

/**
 * Checks the parts of a large task one after the other, so that the report can say how much of it works.
 * `tasks.mjs` reads what this prints.
 */
export async function points(parts) {
  const failed = [];
  const print = (line) => writeSync(1, `${line}\n`);
  print(`parts: ${Object.keys(parts).length}`);
  for (const [name, part] of Object.entries(parts)) {
    let timer;
    const late = new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error("it did not end")), PART_TIME);
    });
    try {
      await Promise.race([part(), late]);
      print("part works");
    } catch (error) {
      failed.push(`${name}: ${error.message.split("\n")[0]}`);
    }
    clearTimeout(timer);
  }
  if (failed.length > 0) console.error(`Error: ${failed.join("; ")}`);
  // Something that the agent wrote may still run.
  process.exit(failed.length > 0 ? 1 : 0);
}

/** Imports a module of the project. */
export const load = (path) => import(pathToFileURL(resolve(path)).href);

/** Runs Node in the project, for a few seconds at most. */
export function node(...args) {
  const env = { ...process.env };
  // Otherwise tests that run inside of tests report to the outer ones.
  delete env.NODE_TEST_CONTEXT;
  return spawnSync(process.execPath, args, { encoding: "utf8", timeout: 10_000, env });
}

/** The text of all files of the project. */
export function allText(folder = ".") {
  const entries = readdirSync(folder, { withFileTypes: true, recursive: true });
  const files = entries.filter((entry) => entry.isFile() && !entry.parentPath.includes("node_modules"));
  return files.map((entry) => readFileSync(join(entry.parentPath, entry.name), "utf8")).join("\n");
}

/** Fails if the agent changed a file that it should have left alone. */
export function unchanged(task, path) {
  const before = readFileSync(join(task, "project", path), "utf8");
  assert.equal(readFileSync(path, "utf8"), before, `${path} was changed`);
}

/** Starts a browser without a window. */
export function openBrowser() {
  return createRequire(import.meta.url)("playwright").chromium.launch();
}
