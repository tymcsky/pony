import { expect, test } from "vitest";
import type { Aside, Event, EventEnvelope, Item, SessionInfo } from "./api";
import { applyEvents, doer, emptyView, firstMessage, groupRows, localAddresses, namedFile, splitGithub, splitQuestion, startedFor, summarize, type ToolEntry, turnOf, wasSent } from "./session";

let seq = 0;
const envelope = (event: Event, at_ms = 0): EventEnvelope => ({ thread_id: "t", seq: ++seq, at_ms, event });
const run = (...events: Event[]) => {
  seq = 0;
  return applyEvents(emptyView, events.map((event) => envelope(event)));
};
const done = (item: Item): Event => ({ type: "item_completed", item });
const user = (text: string): Event => done({ id: `u${text}`, kind: "user_message", text, images: 0 });
const tool = (id: string, name: string, path = ""): Item => ({
  id,
  kind: "tool_call",
  tool: name,
  title: `${name} ${path}`,
  input: { path },
  status: "running",
  output: "",
});
const checkpoint: Event = { type: "checkpoint_saved", checkpoint: { files: "a", messages: 0 } };

test("streamed text is replaced by its final form", () => {
  const item: Item = { id: "a", kind: "agent_message", text: "" };
  const events: Event[] = [
    { type: "turn_started", turn_id: "1" },
    { type: "item_started", item },
    { type: "item_delta", item_id: "a", text: "Hel" },
    { type: "item_delta", item_id: "a", text: "lo" },
  ];
  const view = run(...events);
  expect(view.entries).toMatchObject([{ kind: "text", text: "Hello", streaming: true }]);
  const after = applyEvents(view, [envelope(done({ ...item, text: "Hello." }))]);
  expect(after.entries).toMatchObject([{ text: "Hello.", streaming: false }]);
  expect(view.entries).toMatchObject([{ text: "Hello" }]);
});

test("lists that a model wrote as texts are read too", () => {
  const call = (id: string, name: string, input: unknown): Event => done({ ...tool(id, name), input, status: "succeeded" } as Item);
  const tasks = JSON.stringify([{ title: "Look", status: "completed" }]);
  const findings = JSON.stringify([{ title: "Wrong", detail: "It is.", severity: "low" }]);
  const view = run(call("a", "update_tasks", { tasks }), call("b", "report_findings", { findings }), call("c", "update_tasks", { tasks: [1] }));
  expect(view.tasks).toEqual([{ title: "Look", status: "done" }]);
  expect(view.entries).toContainEqual(expect.objectContaining({ kind: "review", findings: [expect.objectContaining({ title: "Wrong" })] }));
});

test("text from GitHub is told apart", () => {
  expect(splitGithub("Fix it.\n\n<github>\nlog <b>\n</github>")).toEqual([
    { text: "Fix it.", github: false },
    { text: "log <b>", github: true },
  ]);
  expect(splitGithub("plain")).toEqual([{ text: "plain", github: false }]);
});

test("events that were seen already are skipped", () => {
  const view = run(user("a"));
  const again = applyEvents(view, [{ thread_id: "t", seq: 1, at_ms: 0, event: user("a") }]);
  expect(again.entries).toHaveLength(1);
});

test("an undo takes the turn out of the chat", () => {
  const restored: Event = {
    type: "files_restored",
    files: ["x"],
    before: "b",
    conversation: true,
    redo: false,
  };
  const view = run(checkpoint, user("one"), checkpoint, user("two"), restored);
  expect(view.entries.map((entry) => entry.kind)).toEqual(["user", "restored"]);
  expect(view.turns).toMatchObject([{ start: 0 }]);
  expect(view.canRedo).toBe(true);
});

test("a session goes back to any message", () => {
  const start = (turn_id: string): Event => ({ type: "turn_started", turn_id });
  const back = (turn_id: string, before: string, conversation: boolean): Event => ({ type: "files_restored", files: [], before, conversation, redo: false, turn_id });
  const events = ["a", "b", "c"].flatMap((id) => [start(id), checkpoint, user(id), user(`more ${id}`)]);
  const files = run(...events, back("b", "x", false));
  expect(files.entries).toHaveLength(7);
  expect(files.entries.at(-1)).toMatchObject({ text: 'The files went back to before "b". No file changed' });
  expect(files.turns.map(({ id }) => id)).toEqual(["a", "b", "c"]);
  // A message that was added while Pony worked belongs to the turn it was added to.
  expect(turnOf(files, "umore b")?.id).toBe("b");
  expect(firstMessage(files, files.turns[1]!)?.text).toBe("b");

  const chat = run(...events, back("b", "", true));
  expect(chat.entries.map((entry) => entry.kind)).toEqual(["user", "user", "restored"]);
  expect(chat.entries.at(-1)).toMatchObject({ text: 'The chat went back to before "b"' });
  expect(chat.turns.map(({ id }) => id)).toEqual(["a"]);
  expect(chat.canRedo).toBe(false);
});

test("a session that was cut off is not working any more", () => {
  const started: Event = {
    type: "thread_started",
    cwd: "/",
    model: "m",
    effort: "high",
    resumed: true,
  };
  const view = run(
    { type: "turn_started", turn_id: "1" },
    { type: "item_started", item: tool("a", "shell") },
    started,
  );
  expect(view.workingSince).toBeNull();
  expect(view.entries).toMatchObject([{ status: "cancelled" }]);
});

test("a queued message leaves the queue once the model has it", () => {
  const view = { ...run(), queued: ["one", "two"] };
  expect(applyEvents(view, [envelope(user("one"))]).queued).toEqual(["two"]);
});

test("tool calls between two answers are one row with a summary", () => {
  const view = run(
    user("go"),
    done(tool("a", "read_file", "x")),
    done(tool("b", "read_file", "x")),
    done(tool("c", "grep")),
    done(tool("d", "shell")),
    done(tool("e", "remember")),
    done({ id: "f", kind: "agent_message", text: "Done." }),
  );
  const rows = groupRows(view.entries);
  expect(rows.map((row) => row.kind)).toEqual(["user", "work", "text"]);
  const steps = (rows[1] as { steps: ToolEntry[] }).steps;
  expect(summarize(steps)).toBe("Read a file, searched, ran a command, remember ");
});

test("a call that failed before it had a title is in the line above the steps", () => {
  const failed = { ...tool("c", "background_output"), title: "", status: "failed", output: "There is no background command 2." } as Item;
  const { entries } = run(done(tool("a", "write_file", "a")), done(tool("b", "write_file", "b")), done(failed));
  expect(summarize(entries as ToolEntry[])).toBe("Edited 2 files, background output");
  expect(summarize([...entries.slice(0, 1), { ...entries[2], title: "" }] as ToolEntry[])).toBe("Edited a file");
});

test("addresses of local servers are found in colored output", () => {
  const output = "  Local: \x1b[36mhttp://localhost:\x1b[1m5173\x1b[22m/\x1b[39m\nhttps://example.com:80/";
  expect(localAddresses(output)).toEqual(["http://localhost:5173"]);
  expect(localAddresses("on http://0.0.0.0:8000/docs.")).toEqual(["http://localhost:8000/docs"]);
});

test("a question is taken apart from its choices", () => {
  const approval = { id: "a", item_id: "1", tool: "ask_user", title: "Which?", reason: "" };
  const detail = "Which?\n1. None of these\n1. SQLite: One file: no server.\n2. None";
  expect(splitQuestion({ ...approval, detail, choices: ["SQLite", "None"] })).toEqual({
    question: "Which?\n1. None of these",
    explanations: ["One file: no server.", ""],
  });
  expect(splitQuestion({ ...approval, detail: "Which?", choices: ["A", "B"] })).toEqual({ question: "Which?", explanations: [] });
});

test("the note above the task of an agent is hidden", () => {
  const view = run(user("<note>\nAnother agent gave you the task below. Decide yourself.\n</note>\n\nCheck."), user("<note>\nMine\n</note>"));
  expect(view.entries.map((entry) => entry.kind === "user" && entry.text)).toEqual(["Check.", "<note>\nMine\n</note>"]);
});

test("a task names who does it only if that is certain", () => {
  const task = { title: "Sound", status: "in_progress" } as const;
  expect(doer({ ...task, agent: "sound" }, [])).toBe("sound");
  expect(doer(task, [{ state: "done" }])).toBeNull();
  expect(doer(task, [{ state: "working" }])).toBeUndefined();
  expect(doer({ ...task, status: "pending" }, [])).toBeUndefined();
});

test("files that an answer names are told apart from other code", () => {
  expect(namedFile("src/game.js:12-20")).toEqual({ path: "src/game.js", line: 12 });
  expect(namedFile("C:\\a\\b.rs")).toEqual({ path: "C:/a/b.rs" });
  expect(namedFile("./index.html")).toEqual({ path: "index.html" });
  for (const other of ["Math.max", "npm run dev", "localhost:3000", "//cdn.example/x.js", "https://a.b/x.js", ".js", "a && b.js"])
    expect(namedFile(other), other).toBeNull();
});

test("an agent that the user stopped has not failed", () => {
  const item = { ...tool("a", "agent"), status: "failed", output: "[The person stopped this agent. Do not start it again.]" } as Item;
  expect(run(done(item)).entries).toMatchObject([{ status: "cancelled" }]);
  const together = { ...item, output: "[It was stopped together with your turn.] Hm" } as Item;
  expect(run(done(together)).entries).toMatchObject([{ status: "cancelled" }]);
});

test("the side chat keeps to itself", () => {
  const aside = (state: Aside["state"], answer = "") => ({ type: "aside_changed", aside: { id: "a", question: "Why?", answer, state } }) as Event;
  const usage = { input: 5, output: 1, cache_read: 0, cache_write: 0 };
  const events: Event[] = [aside("working"), { type: "aside_delta", id: "a", text: "Be" }, { type: "aside_delta", id: "a", text: "cause" }];
  const view = run(...events, { type: "usage_updated", model: "m", usage, cost_usd: 1, aside: true }, aside("stopped"));
  expect(view.asides).toMatchObject([{ answer: "Because", state: "stopped" }]);
  expect(view.entries).toEqual([]);
  expect([view.contextUsed, view.costUsd]).toEqual([0, 1]);
  // It was forgotten in the meantime.
  expect(run(aside("stopped")).asides).toEqual([]);
});

test("suggestions last until the next turn, and the work stays in the chat", () => {
  const task = { title: "Fix the clock", prompt: `In clock.rs, ${"é".repeat(90)}` };
  const events: Event[] = [{ type: "turn_started", turn_id: "1" }, checkpoint, user("a"), { type: "suggested", next: "Run the tests", tasks: [task] }];
  const view = run(...events);
  expect(view.next).toBe("Run the tests");
  expect(view.entries.at(-1)).toMatchObject({ kind: "follow_ups", tasks: [task] });
  const after = applyEvents(view, [envelope({ type: "turn_started", turn_id: "2" })]);
  expect(after.next).toBeNull();
  expect(after.entries).toHaveLength(2);
  const undone = applyEvents(view, [envelope({ type: "files_restored", files: [], before: "", conversation: true, redo: false })]);
  expect(undone.next).toBeNull();
  expect(undone.entries).toMatchObject([{ kind: "restored" }]);
  expect(wasSent(task, view)).toBe(false);
  expect(wasSent(task, { ...view, queued: [task.prompt] })).toBe(true);
  expect(wasSent(task, applyEvents(view, [envelope(user(task.prompt))]))).toBe(true);
  expect(run({ type: "suggested", next: "Go on" }).entries).toEqual([]);

  const session = (cwd: string, preview: string) => ({ session_id: cwd + preview.length, cwd, preview }) as SessionInfo;
  const own = session("/a", `In clock.rs, ${"é".repeat(67)}`);
  expect(startedFor(task, "/a", [session("/b", own.preview), session("/a", "In"), own])).toBe(own);
  expect(startedFor(task, "/c", [own])).toBeUndefined();
});

test("a turn has one review, whose findings keep their marks", () => {
  const report = (id: string, ...findings: [string, string][]): Item => ({
    ...{ id, kind: "tool_call", tool: "report_findings", title: "", status: "succeeded", output: "" },
    input: { findings: findings.map(([title, severity]) => ({ title, severity, detail: "" })) },
  });
  const shown = (view: ReturnType<typeof run>) =>
    view.entries.flatMap((entry) => (entry.kind === "review" ? [entry.findings.map(({ title, mark }) => `${title} ${mark}`)] : []));
  const first = report("a", ["Slow", "low"], ["Crash", "high"]);
  const events: Event[] = [
    { type: "turn_started", turn_id: "1" },
    { type: "item_started", item: { ...first, status: "running" } as Item },
    done(first),
    done(report("b", ["Slow", "low"], ["Leak", "medium"])),
    { type: "finding_marked", item_id: "a", index: 0, mark: "sent" },
    { type: "finding_marked", item_id: "b", index: 1, mark: "dismissed" },
    { type: "turn_completed", turn_id: "1", status: { type: "completed" }, usage: { input: 0, output: 0, cache_read: 0, cache_write: 0 }, cost_usd: null },
  ];
  const view = run(...events);
  expect(shown(view)).toEqual([["Crash open", "Leak dismissed", "Slow sent"]]);
  expect(view.entries.map(({ kind }) => kind)).toEqual(["review", "turn"]);
  expect(shown(run(...events, done(report("c"))))).toHaveLength(2);
});
