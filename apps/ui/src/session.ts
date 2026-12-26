// Turns the events of a session into what the chat shows.
import type {
  AgentInfo,
  Aside,
  BackgroundCommand,
  Approval,
  Effort,
  Event,
  EventEnvelope,
  FollowUp,
  Mode,
  NoticeLevel,
  SessionInfo,
  ToolStatus,
  TurnStatus,
} from "./api";
import { type Finding, findingsOf, joinFindings, listIn } from "./review";

export type Entry = { id: string } & (
  | { kind: "user"; text: string; images: number; files: string[] }
  | { kind: "text"; text: string; streaming: boolean }
  | { kind: "reasoning"; text: string; streaming: boolean }
  | {
      kind: "tool";
      tool: string;
      title: string;
      input: any;
      status: ToolStatus;
      output: string;
      diff?: string | null;
      startedAt: number;
      endedAt?: number;
    }
  | { kind: "review"; findings: Finding[] }
  | { kind: "notice"; level: NoticeLevel; text: string }
  | { kind: "compacted"; summary: string }
  | { kind: "restored"; files: string[]; text: string }
  | { kind: "merged"; files: string[]; conflicts: boolean }
  | { kind: "follow_ups"; tasks: FollowUp[] }
  | { kind: "turn"; status: TurnStatus; seconds: number; costUsd?: number | null }
);

export type ToolEntry = Extract<Entry, { kind: "tool" }>;
export type ReviewEntry = Extract<Entry, { kind: "review" }>;

export interface Task {
  title: string;
  status: "pending" | "in_progress" | "done";
  /** The name of the agent that does it, if the model said so. */
  agent?: string;
}

/** A turn that the user can go back to the start of. */
export interface Turn {
  id: string;
  /** Where it begins in `entries`. */
  start: number;
  /** Whether the project's files from before it are kept. */
  hasFiles: boolean;
  /** What the view showed before it. */
  tasks: Task[];
  contextUsed: number;
}

export interface SessionView {
  entries: Entry[];
  lastSeq: number;
  /** When the running turn started. `null` between turns. */
  workingSince: number | null;
  activity: string;
  approvals: Approval[];
  tasks: Task[];
  agents: AgentInfo[];
  agentActivity: Record<string, string>;
  name: string | null;
  model: string;
  effort: Effort;
  mode: Mode;
  /** The tokens in the last request. */
  contextUsed: number;
  costUsd: number;
  costKnown: boolean;
  /** The side chat, since the app was opened. */
  asides: Aside[];
  /** Messages that the model has not received yet. */
  queued: string[];
  turns: Turn[];
  /** The turn that started last. */
  turnId: string;
  /** What the user could write next, as Pony suggests it. */
  next: string | null;
  /** Whether the last undo can be taken back. */
  canRedo: boolean;
}

export const emptyView: SessionView = {
  entries: [],
  lastSeq: 0,
  workingSince: null,
  activity: "",
  approvals: [],
  tasks: [],
  agents: [],
  agentActivity: {},
  name: null,
  model: "",
  effort: "medium",
  mode: "ask",
  contextUsed: 0,
  costUsd: 0,
  costKnown: true,
  asides: [],
  queued: [],
  turns: [],
  turnId: "",
  next: null,
  canRedo: false,
};

export function applyEvents(before: SessionView, envelopes: EventEnvelope[]): SessionView {
  const view: SessionView = {
    ...before,
    entries: before.entries.slice(),
    agentActivity: { ...before.agentActivity },
  };
  for (const envelope of envelopes) {
    if (envelope.seq <= view.lastSeq) continue;
    view.lastSeq = envelope.seq;
    apply(view, envelope);
  }
  return view;
}

/** Changes `view`, but never an entry in it, so that unchanged entries are not drawn again. */
function apply(view: SessionView, { event, seq, at_ms }: EventEnvelope) {
  const { entries } = view;
  const id = `e${seq}`;
  switch (event.type) {
    case "thread_started":
      view.model = event.model;
      view.effort = event.effort;
      endTurn(view);
      break;
    case "thread_renamed":
      view.name = event.name;
      break;
    case "thread_configured":
      view.model = event.model;
      view.effort = event.effort;
      break;
    case "finding_marked": {
      const { item_id, index, mark } = event;
      const isMeant = (finding: Finding) => finding.item === item_id && finding.index === index;
      const at = entries.findLastIndex((entry) => entry.kind === "review" && entry.findings.some(isMeant));
      const review = entries[at];
      if (review?.kind !== "review") break;
      entries[at] = { ...review, findings: review.findings.map((finding) => (isMeant(finding) ? { ...finding, mark } : finding)) };
      break;
    }
    case "mode_changed":
      view.mode = event.mode;
      break;
    case "checkpoint_saved":
      view.turns = [
        ...view.turns,
        {
          id: view.turnId,
          start: entries.length,
          hasFiles: event.checkpoint.files != null,
          tasks: view.tasks,
          contextUsed: view.contextUsed,
        },
      ];
      view.canRedo = false;
      break;
    case "compacted":
      view.contextUsed = 0;
      view.next = null;
      entries.push({ id, kind: "compacted", summary: event.summary });
      break;
    case "files_restored": {
      const { files, conversation, redo } = event;
      view.next = null;
      const text = describeReturn(view, event);
      if (redo) view.canRedo = false;
      else if (event.before) view.canRedo = true;
      if (conversation) {
        const known = view.turns.findIndex((turn) => turn.id === event.turn_id);
        const at = known < 0 ? view.turns.length - 1 : known;
        const turn = view.turns[at];
        if (turn) {
          entries.length = turn.start;
          view.tasks = turn.tasks;
          view.contextUsed = turn.contextUsed;
          view.turns = view.turns.slice(0, at);
        }
      }
      entries.push({ id, kind: "restored", files, text });
      break;
    }
    case "copy_merged":
      // From here on, going back brings no files back.
      view.canRedo = false;
      view.turns = view.turns.map((turn) => ({ ...turn, hasFiles: false }));
      entries.push({ id, kind: "merged", files: event.files, conflicts: event.conflicts });
      break;
    case "turn_started":
      view.workingSince = at_ms;
      view.turnId = event.turn_id;
      view.next = null;
      view.activity = "";
      break;
    case "item_started":
    case "item_completed": {
      const { item } = event;
      const done = event.type === "item_completed";
      const at = findEntry(entries, item.id);
      const old = at < 0 ? undefined : entries[at];
      let entry: Entry;
      switch (item.kind) {
        case "user_message": {
          entry = { id: item.id, kind: "user", text: withoutNote(item.text), images: item.images, files: item.files ?? [] };
          const queued = view.queued.indexOf(item.text);
          if (done && queued >= 0) view.queued = view.queued.filter((_, index) => index !== queued);
          break;
        }
        case "agent_message":
          entry = { id: item.id, kind: "text", text: item.text, streaming: !done };
          break;
        case "reasoning":
          entry = { id: item.id, kind: "reasoning", text: item.text, streaming: !done };
          break;
        case "tool_call": {
          const { tool, input, output, diff } = item;
          // A call that failed before Pony knew what it would do has none in older sessions.
          const title = item.title || nameOf(tool);
          // For the model it is an error that the answer is missing. For the user nothing failed.
          const stopped = item.status === "failed" && /^\[(?:The person stopped this agent|It was stopped)[. ]/.test(output);
          const status = stopped ? "cancelled" : item.status;
          const startedAt = old?.kind === "tool" ? old.startedAt : at_ms;
          const endedAt = done ? at_ms : undefined;
          entry = {
            id: item.id,
            kind: "tool",
            ...{ tool, title, input, status, output, diff, startedAt, endedAt },
          };
          if (tool === "update_tasks" && status !== "failed") view.tasks = tasksOf(input) ?? view.tasks;
          if (tool === "report_findings" && status === "succeeded") {
            if (at >= 0) entries.splice(at, 1);
            addFindings(entries, item.id, findingsOf(item.id, input));
            return;
          }
          break;
        }
        default:
          return;
      }
      if (at < 0) entries.push(entry);
      else entries[at] = entry;
      if (!done) view.activity = "";
      break;
    }
    case "item_delta": {
      const at = findEntry(entries, event.item_id);
      const old = entries[at];
      if (!old) break;
      if (old.kind === "tool") entries[at] = { ...old, output: old.output + event.text };
      else if (old.kind === "text" || old.kind === "reasoning")
        entries[at] = { ...old, text: old.text + event.text };
      break;
    }
    case "activity":
      view.activity = event.message;
      break;
    case "approval_requested":
      view.approvals = [...view.approvals, event.approval];
      break;
    case "approval_resolved":
      view.approvals = view.approvals.filter(({ id }) => id !== event.approval_id);
      break;
    case "agent_changed": {
      const others = view.agents.filter(({ name }) => name !== event.agent.name);
      const at = view.agents.findIndex(({ name }) => name === event.agent.name);
      others.splice(at < 0 ? others.length : at, 0, event.agent);
      view.agents = others;
      break;
    }
    case "agent_activity":
      view.agentActivity[event.name] = event.message;
      break;
    case "usage_updated":
      if (!event.aside)
        view.contextUsed =
          event.usage.input + event.usage.cache_read + event.usage.cache_write + event.usage.output;
      view.costUsd += event.cost_usd ?? 0;
      view.costKnown &&= event.cost_usd != null;
      break;
    case "aside_changed": {
      const { aside } = event;
      const known = view.asides.find(({ id }) => id === aside.id);
      if (!known && aside.state === "working") view.asides = [...view.asides, aside];
      // What was written before it was stopped can still help.
      const shown = { ...aside, answer: aside.answer || (known?.answer ?? "") };
      view.asides = view.asides.map((one) => (one === known ? shown : one));
      break;
    }
    case "aside_delta":
      view.asides = view.asides.map((one) => (one.id === event.id ? { ...one, answer: one.answer + event.text } : one));
      break;
    case "suggested":
      view.next = event.next ?? null;
      if (event.tasks?.length) entries.push({ id, kind: "follow_ups", tasks: event.tasks });
      break;
    case "notice":
      entries.push({ id, kind: "notice", level: event.level, text: event.message });
      break;
    case "turn_completed": {
      const seconds = view.workingSince ? (at_ms - view.workingSince) / 1000 : 0;
      endTurn(view);
      entries.push({
        id,
        kind: "turn",
        status: event.status,
        seconds,
        costUsd: event.cost_usd,
      });
      break;
    }
  }
}

/** The name of a tool in words, such as "Background output". */
function nameOf(tool: string): string {
  const words = tool.split("_").filter(Boolean).join(" ");
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** The steps in the input of a call. `undefined` if it is not checked yet and has something else. */
function tasksOf(input: unknown): Task[] | undefined {
  const tasks = listIn(input, "tasks");
  if (!tasks.every((task) => typeof task?.title === "string")) return undefined;
  // Some models know the last status by this name, and Pony takes it too.
  return tasks.map((task) => ({ ...task, status: task.status === "completed" ? "done" : task.status }));
}

/** One turn has one review, also if the model reports its findings in several calls. */
function addFindings(entries: Entry[], id: string, findings: Finding[]) {
  const at = entries.findLastIndex(({ kind }) => kind === "review" || kind === "turn");
  const known = entries[at];
  if (known?.kind === "review") entries[at] = { ...known, findings: joinFindings(known.findings, findings) };
  else entries.push({ id, kind: "review", findings: joinFindings([], findings) });
}

export function latestReview(entries: Entry[]): ReviewEntry | undefined {
  return entries.findLast((entry): entry is ReviewEntry => entry.kind === "review");
}

/** The message that a turn started with. `undefined` if an agent started it. */
export function firstMessage({ entries, turns }: SessionView, turn: Turn): Extract<Entry, { kind: "user" }> | undefined {
  const end = turns[turns.indexOf(turn) + 1]?.start ?? entries.length;
  for (let at = turn.start; at < end; at++) {
    const entry = entries[at];
    if (entry?.kind === "user") return entry;
  }
  return undefined;
}

/** The turn that a message belongs to. `undefined` if the session cannot go back there. */
export function turnOf({ entries, turns }: SessionView, message: string): Turn | undefined {
  const at = entries.findIndex(({ id }) => id === message);
  return at < 0 ? undefined : turns.findLast(({ start }) => start <= at);
}

function describeReturn(view: SessionView, event: Extract<Event, { type: "files_restored" }>): string {
  const same = event.files.length === 0 ? ". No file changed" : "";
  if (event.redo) return `Brought the changes back${same}`;
  const turn = view.turns.find(({ id }) => id === event.turn_id);
  const message = turn && firstMessage(view, turn)?.text.split("\n")[0];
  const where = message ? `to before "${message.length > 60 ? `${message.slice(0, 59)}…` : message}"` : "by one turn";
  if (!event.before) return `The chat went back ${where}`;
  return `${event.conversation ? "The files and the chat" : "The files"} went back ${where}${same}`;
}

/** A session that was cut off can also end inside a turn. */
function endTurn(view: SessionView) {
  view.workingSince = null;
  view.activity = "";
  view.approvals = [];
  view.entries.forEach((entry, at) => {
    if (entry.kind === "tool" && entry.status === "running")
      view.entries[at] = { ...entry, status: "cancelled" };
    else if ((entry.kind === "text" || entry.kind === "reasoning") && entry.streaming)
      view.entries[at] = { ...entry, streaming: false };
  });
}

/** Entries that still change are near the end. */
function findEntry(entries: Entry[], id: string): number {
  return entries.findLastIndex((entry) => entry.id === id);
}

export type Row = Entry | { kind: "work"; id: string; steps: Entry[] };

/** Puts the tool calls between two answers into one row. */
export function groupRows(entries: Entry[]): Row[] {
  const rows: Row[] = [];
  for (const entry of entries) {
    const isResult = entry.kind === "tool" && (entry.tool === "present_plan" || (entry.tool === "save_artifact" && entry.status === "succeeded"));
    if (entry.kind === "tool" && !isResult) {
      if (entry.tool === "update_tasks") continue;
      const last = rows.at(-1);
      if (last?.kind === "work") last.steps.push(entry);
      else rows.push({ kind: "work", id: `w${entry.id}`, steps: [entry] });
    } else if (entry.kind === "reasoning" && rows.at(-1)?.kind === "work") {
      (rows.at(-1) as { steps: Entry[] }).steps.push(entry);
    } else {
      rows.push(entry);
    }
  }
  return rows;
}

/** Whether an agent still has something to do. */
export const isActive = (state: AgentInfo["state"]) => state === "working" || state === "waiting";

/**
 * Who does a task: `null` for Pony itself, or the name of an agent. `undefined` if that is not
 * certain, because agents work and the model did not say which of them has the task.
 */
export function doer(task: Task, agents: Pick<AgentInfo, "state">[]): string | null | undefined {
  if (task.agent?.trim()) return task.agent.trim();
  if (task.status !== "in_progress") return undefined;
  return agents.some(({ state }) => isActive(state)) ? undefined : null;
}

/** What `/tasks` and the line above the prompt box count. */
export function running(agents: AgentInfo[], background: BackgroundCommand[]) {
  return {
    agents: agents.filter(({ state }) => isActive(state)),
    commands: background.filter(({ end }) => end == null),
  };
}

/** Whether the user sent some suggested work in the session that it was suggested in. */
export function wasSent({ prompt }: FollowUp, { entries, queued }: Pick<SessionView, "entries" | "queued">): boolean {
  return queued.includes(prompt) || entries.some((entry) => entry.kind === "user" && entry.text === prompt);
}

/** The session that does some suggested work. A session shows the start of its first message. */
export function startedFor(task: FollowUp, cwd: string, sessions: SessionInfo[]): SessionInfo | undefined {
  const preview = [...task.prompt].slice(0, 80).join("");
  return sessions.find((session) => session.cwd === cwd && session.preview === preview);
}

const EXTENSIONS =
  /\.(?:[cm]?[jt]sx?|rs|py|rb|go|java|kt|cs?|cc|cpp|hp?p?|swift|php|lua|sh|ps1|bat|cmd|html?|s?css|less|vue|svelte|json[c5]?|ya?ml|toml|ini|xml|svg|png|jpe?g|gif|webp|md|txt|csv|sql|lock|glsl|wgsl)$/i;

/** The file that a piece of code in an answer names, such as `src/game.js:12`, with its line. */
export function namedFile(text: string): { path: string; line?: number } | null {
  const [, name = "", line] = /^(.+?)(?::(\d+)(?:[:-]\d+)*)?$/.exec(text) ?? [];
  // A name with a slash can also be an address, a command or a route.
  if (!/^(?:[a-z]:[\\/])?[\w@.+()[\]\\/-]+$/i.test(name) || /^\/\/|^\.[^.\\/]*$/.test(name) || !EXTENSIONS.test(name)) return null;
  const path = name.replace(/\\/g, "/").replace(/^\.\//, "");
  return line ? { path, line: Number(line) } : { path };
}

const KINDS: [string[], string, string, string][] = [
  [["edit_file", "write_file"], "Edited", "file", "files"],
  [["read_file"], "Read", "file", "files"],
  [["rename"], "Renamed", "name", "names"],
  [["move_code"], "Moved code", "time", "times"],
  [["glob", "grep"], "Searched", "time", "times"],
  [["shell"], "Ran", "command", "commands"],
  [["open_app"], "Opened", "app", "apps"],
  [["use_app"], "Used the app", "time", "times"],
  [["web_fetch"], "Loaded", "page", "pages"],
  [["web_search"], "Searched the web", "time", "times"],
  [["agent"], "Started", "agent", "agents"],
  [["message_agent"], "Wrote to", "agent", "agents"],
];

/** One line for a group of tool calls, such as "Read 3 files, ran a command". */
export function summarize(tools: ToolEntry[]): string {
  const parts: string[] = [];
  let left = tools;
  for (const [names, verb, one, many] of KINDS) {
    const calls = left.filter(({ tool }) => names.includes(tool));
    if (calls.length === 0) continue;
    left = left.filter(({ tool }) => !names.includes(tool));
    const paths = calls.map(({ input, id }) => input?.path ?? id);
    const count = one === "file" ? new Set(paths).size : calls.length;
    if (one === "time") parts.push(count === 1 ? verb : `${verb} ${count} ${many}`);
    else parts.push(`${verb} ${count === 1 ? (/^a/.test(one) ? "an" : "a") : count} ${count === 1 ? one : many}`);
  }
  if (left.length === 1 && left[0]) parts.push(left[0].title);
  else if (left.length > 1) parts.push(`Used ${left.length} other tools`);
  const [first = "", ...rest] = parts.filter(Boolean);
  return [first, ...rest.map((part) => part.charAt(0).toLowerCase() + part.slice(1))].join(", ");
}

const LOCAL = /\bhttps?:\/\/(?:localhost|127\.0\.0\.1|\[::1\]|0\.0\.0\.0):\d{2,5}(?:\/[\w\-./]*)?/g;

/** Addresses of servers on this computer that a text mentions. */
export function localAddresses(text: string): string[] {
  const plain = text.replace(/\x1b\[[0-9;]*m/g, "");
  const found = plain.match(LOCAL) ?? [];
  return [...new Set(found.map((url) => url.replace("0.0.0.0", "localhost").replace(/[./]+$/, "")))];
}

/** Takes the question and what each choice means out of the text, which lists the choices as well. */
export function splitQuestion({ detail, choices = [] }: Approval): { question: string; explanations: string[] } {
  let end = detail.length;
  const explanations: string[] = [];
  for (const [index, label] of [...choices.entries()].reverse()) {
    const start = `\n${index + 1}. ${label}`;
    const at = detail.lastIndexOf(start, end - start.length);
    if (at < 0) return { question: detail, explanations: [] };
    explanations.unshift(detail.slice(at + start.length, end).replace(/^: /, ""));
    end = at;
  }
  return { question: detail.slice(0, end), explanations };
}

/** An agent finds a note above its task, which says how to answer. The user need not read it. */
function withoutNote(text: string): string {
  return text.replace(/^<note>\nAnother agent gave you the task below\.[^]*?\n<\/note>\n+/, "");
}

/** A message in parts. Pony marks what it took from GitHub, such as the log of a check. */
export function splitGithub(text: string): { text: string; github: boolean }[] {
  return text
    .split(/<github>([\s\S]*?)(?:<\/github>|$)/)
    .map((part, index) => ({ text: part.trim(), github: index % 2 === 1 }))
    .filter((part) => part.text);
}
