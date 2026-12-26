// Finds the tasks, makes a folder for each try, and checks what is in it afterwards.
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const FOLDER = join(import.meta.dirname, "..", "tasks");

export function allTasks() {
  return readdirSync(FOLDER)
    .sort()
    .map((name) => {
      const folder = join(FOLDER, name);
      return { name, folder, prompt: readFileSync(join(folder, "prompt.md"), "utf8").trim() };
    });
}

/** What a task needs and this computer does not have, or nothing. */
export function missing({ folder }) {
  const list = join(folder, "needs.txt");
  if (!existsSync(list)) return;
  const { resolve } = createRequire(import.meta.url);
  const has = (name) => {
    try {
      return Boolean(resolve(name));
    } catch {
      return false;
    }
  };
  return readFileSync(list, "utf8").split(/\s+/).filter(Boolean).find((name) => !has(name));
}

function runScript(path, cwd) {
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT;
  return spawnSync(process.execPath, [path], { cwd, encoding: "utf8", timeout: 120_000, env });
}

/** Makes a new folder with the files that a task starts with. */
export function prepare({ name, folder }) {
  const project = mkdtempSync(join(tmpdir(), `pony-eval-${name}-`));
  if (existsSync(join(folder, "project"))) cpSync(join(folder, "project"), project, { recursive: true });
  const setup = join(folder, "setup.mjs");
  if (existsSync(setup)) {
    const { status, stderr } = runScript(setup, project);
    if (status !== 0) throw new Error(`The task ${name} could not be set up: ${stderr}`);
  }
  return project;
}

/** Puts in the known solution, which shows that a task can be done and its check is right. */
export function solve({ folder }, project) {
  if (existsSync(join(folder, "solution"))) cpSync(join(folder, "solution"), project, { recursive: true });
  const script = join(folder, "solution.mjs");
  if (existsSync(script)) runScript(script, project);
}

/** Looks at the result. `share` says how much of it is right, and `problem` what is wrong, if anything. */
export function check({ folder }, project) {
  const { status, stdout, stderr } = runScript(join(folder, "check.mjs"), project);
  if (status === 0) return { share: 1 };
  const parts = Number(stdout.match(/^parts: (\d+)$/m)?.[1] ?? 0);
  const share = parts && stdout.match(/^part works$/gm)?.length / parts;
  return { share: share || 0, problem: whatFailed(stderr) };
}

function whatFailed(stderr) {
  const reason = stderr.match(/^\w*(?:Error|Exception)[^\n]*(?:\n[^\n]+)?/m)?.[0] ?? stderr.trim();
  return (reason || "The check did not end.").slice(0, 300);
}
