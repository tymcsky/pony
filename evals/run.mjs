// Lets an agent do the tasks and writes down how it went. See README.md.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { AGENTS, work } from "./lib/agents.mjs";
import { compare, report } from "./lib/report.mjs";
import { allTasks, check, missing, prepare } from "./lib/tasks.mjs";

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    agent: { type: "string", default: "pony" },
    program: { type: "string" },
    model: { type: "string" },
    effort: { type: "string" },
    label: { type: "string" },
    tasks: { type: "string" },
    runs: { type: "string", default: "3" },
    minutes: { type: "string", default: "15" },
    keep: { type: "boolean", default: false },
  },
});

// The agent starts in another folder, so a path has to be a whole one. A bare name is looked up in PATH.
if (values.program && /[\\/]/.test(values.program)) values.program = resolve(values.program);

async function tryOnce(agent, task) {
  const project = prepare(task);
  const done = await work(agent.command(values, task.prompt), project, Number(values.minutes) * 60);
  const { share, problem } = check(task, project);
  // What is there may be right, but nobody waits that long.
  const passed = !problem && !done.late;
  if (values.keep) console.log(`  ${project}`);
  else rmSync(project, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  return {
    task: task.name,
    passed,
    share,
    problem: done.late ? "It took too long." : problem,
    seconds: done.seconds,
    // What it says at the end matters if it could not work at all.
    errors: done.code === 0 ? undefined : done.errors,
    ...agent.read(done.output),
  };
}

function chosenTasks() {
  const wanted = values.tasks?.split(",");
  const matches = (name, one) => (one.endsWith("*") ? name.startsWith(one.slice(0, -1)) : name === one);
  const tasks = allTasks().filter(({ name }) => !wanted || wanted.some((one) => matches(name, one)));
  const unknown = wanted?.find((one) => !tasks.some(({ name }) => matches(name, one)));
  if (unknown) throw new Error(`There is no task ${unknown}.`);
  return tasks.filter((task) => {
    const lacks = missing(task);
    if (lacks) console.log(`${task.name} is left out, because ${lacks} is not installed.`);
    return !lacks;
  });
}

async function run() {
  const agent = AGENTS[values.agent];
  if (!agent) throw new Error(`There is no agent ${values.agent}. There are ${Object.keys(AGENTS).join(" and ")}.`);
  const tasks = chosenTasks();
  const label = values.label ?? values.agent;
  const started = new Date().toISOString();
  const folder = join(import.meta.dirname, "results");
  mkdirSync(folder, { recursive: true });
  const file = join(folder, `${started.replaceAll(/[:.]/g, "-")}-${label.replaceAll(/[^\w-]/g, "_")}.json`);
  const result = { label, agent: values.agent, model: values.model, effort: values.effort, started, tries: [] };
  // All tasks once, and then again, so that a run that is stopped early still says something.
  for (let round = 1; round <= Number(values.runs); round++) {
    for (const task of tasks) {
      const one = await tryOnce(agent, task);
      result.tries.push(one);
      writeFileSync(file, JSON.stringify(result, null, 1));
      const how = one.passed ? "passed" : `${Math.round(one.share * 100)}% right: ${one.problem.replaceAll("\n", " ")}`;
      console.log(`${round} ${task.name} (${Math.round(one.seconds)} s) ${how}`);
    }
  }
  console.log(`\n${report(result)}\n\n${file}`);
}

const [command = "run", ...files] = positionals;
if (command === "compare" && files.length === 2) {
  const [first, second] = files.map((path) => JSON.parse(readFileSync(path, "utf8")));
  console.log(compare(first, second));
} else if (command === "run" && files.length === 0) {
  await run();
} else {
  console.error("Use `node evals/run.mjs [options]` or `node evals/run.mjs compare <file> <file>`.");
  process.exitCode = 2;
}
