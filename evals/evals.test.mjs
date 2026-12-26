// Checks the tasks themselves and the report. This needs no model.
import assert from "node:assert/strict";
import { rmSync } from "node:fs";
import { describe, test } from "node:test";
import { AGENTS, work } from "./lib/agents.mjs";
import { compare, rate, report } from "./lib/report.mjs";
import { allTasks, check, missing, prepare, solve } from "./lib/tasks.mjs";

describe("tasks", { concurrency: 4 }, () => {
  for (const task of allTasks()) {
    test(`${task.name} fails at first and passes with its solution`, { skip: missing(task) }, () => {
      const project = prepare(task);
      try {
        assert.ok(check(task, project).problem, "it passes before anybody did something");
        solve(task, project);
        assert.deepEqual(check(task, project), { share: 1 });
      } finally {
        rmSync(project, { recursive: true, force: true });
      }
    });
  }
});

const tries = (task, ...results) =>
  results.map((passed) => ({ task, passed, seconds: 2, written: 10, calls: 1, failedCalls: 0 }));

test("each task counts the same", () => {
  assert.equal(rate([...tries("a", true, true, true, true), ...tries("b", false)]).share, 0.5);
  assert.equal(rate(tries("a", true, true)).error, 0);
  assert.match(report({ tries: tries("a", true, false) }), /\| a \| 1 of 2 \| 50% \| 2 \| 10 \| 1 \| 0 \|/);
});

test("a try can be right in part", () => {
  const half = { ...tries("a", false)[0], share: 0.5 };
  assert.equal(rate([half, ...tries("a", true)]).share, 0.75);
  assert.match(report({ tries: [half] }), /\| a \| 0 of 1 \| 50% \|/);
});

test("a comparison says what can be chance", () => {
  const set = (label, ...results) => ({ label, tries: tries("a", ...results) });
  const [bad, mixed, good] = [set("old", false, false), set("new", true, false), set("new", true, true)];
  assert.match(compare(bad, good), /\+100 points, more than chance/);
  assert.match(compare(bad, mixed), /\+50 points, which can be chance/);
  assert.match(compare(set("old", false), set("new", true)), /nobody can say/);
});

test("reads what the agents report", () => {
  const lines = (...all) => all.map((line) => JSON.stringify(line)).join("\n");
  const pony = AGENTS.pony.read(
    lines(
      { event: { type: "item_completed", item: { kind: "tool_call", status: "failed" } } },
      { event: { type: "notice", message: "Trying again" } },
      { event: { type: "turn_completed", usage: { input: 5, output: 7, cache_read: 20, cache_write: 0 } } },
    ),
  );
  assert.deepEqual(pony, { read: 25, written: 7, calls: 1, failedCalls: 1, notices: ["Trying again"] });
  const tokens = { input: 5, output: 7, reasoning: 3, cache: { read: 20, write: 0 } };
  const opencode = AGENTS.opencode.read(
    `not json\n${lines(
      { type: "tool_use", part: { state: { status: "completed" } } },
      { type: "step_finish", part: { tokens } },
    )}`,
  );
  assert.deepEqual(opencode, { read: 25, written: 10, calls: 1, failedCalls: 0, notices: [] });
});

test("an agent that does not end is stopped", async () => {
  const program = [process.execPath, "-e", "console.log(1); setInterval(() => {}, 1000)"];
  const { late, output } = await work(program, ".", 1);
  assert.deepEqual([late, output.trim()], [true, "1"]);
});
