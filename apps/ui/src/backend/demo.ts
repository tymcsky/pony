// Made-up sessions, for working on the interface without Pony behind it.
import type { AgentInfo, Approval, Backend, Changes, Event, EventEnvelope, FileEntry, Methods, Notification, SessionInfo } from "../api";

const usage = { input: 1200, output: 900, cache_read: 31000, cache_write: 2100 };
const minutes = (count: number) => Date.now() - count * 60_000;
const WEB = "C:\\Users\\sam\\projects\\trailmap";
const API = "C:\\Users\\sam\\projects\\ledger";

function session(id: string, cwd: string, name: string, change: Partial<SessionInfo> = {}): SessionInfo {
  return {
    session_id: id,
    cwd,
    name,
    preview: name,
    state: "idle",
    model: "local",
    effort: "medium",
    mode: "ask",
    usage,
    cost_usd: 0,
    cost_incomplete: true,
    context_tokens: 18_200,
    context_limit: 65_536,
    agents: [],
    background: [],
    created_ms: minutes(300),
    updated_ms: minutes(60),
    loaded: true,
    archived: false,
    ...change,
  };
}

const DIFF = `--- a/src/map/route.ts
+++ b/src/map/route.ts
@@ -12,9 +12,14 @@ export interface Route {
 
 /** The length of a route in meters. */
 export function distance(points: Point[]): number {
-  let total = 0;
-  for (let i = 0; i < points.length; i++) {
-    total += haversine(points[i], points[i + 1]);
+  let total = 0;
+  // The last point has no next one.
+  for (let i = 0; i < points.length - 1; i++) {
+    total += haversine(points[i], points[i + 1]);
   }
   return total;
 }
+
+export function isLoop(points: Point[]): boolean {
+  return points.length > 2 && haversine(points[0], points.at(-1)!) < 30;
+}
`;
const HUNKS = DIFF.slice(DIFF.indexOf("@@"));
const TEST = `@@ -0,0 +1,9 @@
+import { expect, test } from "vitest";
+import { distance, isLoop } from "./route";
+
+test("a route with one point has no length", () => {
+  expect(distance([{ lat: 47.1, lon: 11.4 }])).toBe(0);
+});
+
+test("a loop ends where it starts", () => {
+  expect(isLoop([])).toBe(false);
`;

const changes: Changes = {
  repository: true,
  branch: "fix-distance",
  base: "main",
  omitted: 0,
  files: [
    { path: "src/map/route.test.ts", status: "added", added: 9, removed: 0, binary: false, patch: TEST },
    { path: "src/map/route.ts", status: "modified", added: 9, removed: 3, binary: false, patch: HUNKS },
    { path: "public/marker.png", status: "modified", added: 0, removed: 0, binary: true, patch: null },
  ],
};

const FILES: Record<string, string> = {
  "src/map/route.ts": `import { haversine, type Point } from "./geo";

export interface Route {
  name: string;
  points: Point[];
}

/** The length of a route in meters. */
export function distance(points: Point[]): number {
  let total = 0;
  // The last point has no next one.
  for (let i = 0; i < points.length - 1; i++) {
    total += haversine(points[i], points[i + 1]);
  }
  return total;
}
`,
  "README.md": "# Trailmap\n\nPlan day hikes on a map.\n",
  "package.json": '{\n  "name": "trailmap",\n  "scripts": { "dev": "vite" }\n}\n',
};

const history: Event[] = [
  { type: "thread_started", cwd: WEB, model: "local", effort: "medium", resumed: false },
  { type: "turn_started", turn_id: "1" },
  { type: "checkpoint_saved", checkpoint: { files: "a", messages: 0 } },
  { type: "item_completed", item: { id: "1", kind: "user_message", images: 0, text: "The distance of every route shows as NaN. Find out why and fix it. Also add a way to tell if a route is a loop." } },
  { type: "item_completed", item: { id: "2", kind: "reasoning", text: "NaN usually comes from arithmetic on undefined. I'll look at where the distance is computed." } },
  { type: "item_completed", item: { id: "3", kind: "agent_message", text: "I'll start with the code that adds up the distance." } },
  { type: "item_completed", item: { id: "4", kind: "tool_call", tool: "grep", title: "Search haversine", input: { pattern: "haversine" }, status: "succeeded", output: "src/map/geo.ts:8:export function haversine(a: Point, b: Point): number {\nsrc/map/route.ts:16:    total += haversine(points[i], points[i + 1]);" } },
  { type: "item_completed", item: { id: "5", kind: "tool_call", tool: "read_file", title: "Read src/map/route.ts", input: { path: "src/map/route.ts" }, status: "succeeded", output: "1  import { haversine, type Point } from \"./geo\";\n2  \n3  export interface Route {" } },
  { type: "item_completed", item: { id: "6", kind: "tool_call", tool: "read_file", title: "Read src/map/geo.ts", input: { path: "src/map/geo.ts" }, status: "succeeded", output: "1  export interface Point {" } },
  { type: "item_completed", item: { id: "7", kind: "tool_call", tool: "update_tasks", title: "Tasks: 1 of 3 done", status: "succeeded", output: "", input: { tasks: [{ title: "Find where NaN comes from", status: "done" }, { title: "Fix the distance and add isLoop", status: "in_progress" }, { title: "Add tests and run them", status: "pending" }] } } },
  { type: "item_completed", item: { id: "8", kind: "agent_message", text: "Found it. The loop in `distance` runs one step too far: for the last point, `points[i + 1]` is `undefined`, so `haversine` returns `NaN` and the whole sum becomes `NaN`.\n\nI'll stop the loop one point earlier:\n\n```ts\nfor (let i = 0; i < points.length - 1; i++) {\n  total += haversine(points[i], points[i + 1]);\n}\n```" } },
  { type: "item_completed", item: { id: "9", kind: "tool_call", tool: "edit_file", title: "Edit src/map/route.ts", input: { path: "src/map/route.ts" }, status: "succeeded", output: "", diff: DIFF } },
  { type: "item_completed", item: { id: "10", kind: "tool_call", tool: "write_file", title: "Create src/map/route.test.ts", input: { path: "src/map/route.test.ts" }, status: "succeeded", output: "", diff: TEST } },
  { type: "usage_updated", model: "local", usage: { input: 18_200, output: 640, cache_read: 0, cache_write: 0 }, cost_usd: null },
];
const approval: Approval = {
  id: "a1",
  item_id: "11",
  tool: "shell",
  title: "npm test -- route",
  detail: "npm test -- route",
  reason: "no rule allows this command",
  session_scope: "exactly this command",
};

const agents: AgentInfo[] = (["tile-cache", "settings-page", "sync-tests"] as const).map((name, index) => ({
  id: `a${index}`,
  name,
  kind: index === 2 ? "explore" : "work",
  task: ["Store the tiles of a route in IndexedDB", "Add a page that lists the saved routes", "Find out which tests cover the sync"][index]!,
  state: (["working", "waiting", "done"] as const)[index]!,
  usage,
  cost_usd: 0,
  cost_incomplete: true,
}));

export function demo(): Backend {
  let handler: (notification: Notification) => void = () => {};
  const sessions = new Map(
    [
      session("s1", WEB, "Fix the NaN route distance", { state: "needs_you", updated_ms: minutes(1), agents: [], background: [{ id: 1, title: "npm run dev" }] }),
      session("s2", WEB, "Offline tiles for saved routes", { state: "working", updated_ms: minutes(4), agents }),
      session("s3", WEB, "Move the map to vector tiles", { updated_ms: minutes(60 * 26) }),
      session("s4", API, "Import bank statements from CSV", { updated_ms: minutes(60 * 3) }),
      session("s5", API, "Round amounts to cents", { updated_ms: minutes(60 * 24 * 6), loaded: false }),
    ].map((info) => [info.session_id, info]),
  );
  const logs = new Map<string, EventEnvelope[]>();
  const emit = (id: string, event: Event, live = true) => {
    const log = logs.get(id) ?? [];
    logs.set(id, log);
    const envelope = { thread_id: id, seq: log.length + 1, at_ms: Date.now() - (live ? 0 : 42_000), event };
    log.push(envelope);
    if (live) handler({ method: "event", params: envelope });
  };
  for (const event of history) emit("s1", event, false);
  emit("s1", { type: "approval_requested", approval }, false);
  const change = (id: string, part: Partial<SessionInfo>) => {
    const info = { ...sessions.get(id)!, ...part, updated_ms: Date.now() };
    sessions.set(id, info);
    handler({ method: "sessions/changed", params: info });
  };
  const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  const say = async (id: string, text: string) => {
    const item = { id: `m${Math.random()}`, kind: "agent_message" as const, text: "" };
    emit(id, { type: "item_started", item });
    for (const word of text.split(/(?<= )/)) {
      emit(id, { type: "item_delta", item_id: item.id, text: word });
      await wait(25);
    }
    emit(id, { type: "item_completed", item: { ...item, text } });
  };
  const finish = (id: string) => {
    emit(id, { type: "turn_completed", turn_id: "1", status: { type: "completed" }, usage, cost_usd: null });
    change(id, { state: "idle" });
  };

  const terminals = new Map<string, { terminal_id: string; cwd: string; title: string; text: string }>();
  const print = (id: string, text: string) => {
    const terminal = terminals.get(id)!;
    terminal.text += text;
    handler({ method: "terminal", params: { type: "output", terminal_id: id, text, end: terminal.text.length } });
  };

  const methods: { [M in keyof Methods]: (params: Methods[M][0]) => Methods[M][1] | Promise<Methods[M][1]> } = {
    "sessions/list": () => [...sessions.values()],
    "sessions/start": ({ cwd, mode }) => {
      const info = session(`n${sessions.size}`, cwd, "", { mode: mode ?? "ask", updated_ms: Date.now(), context_tokens: 0 });
      sessions.set(info.session_id, info);
      emit(info.session_id, { type: "thread_started", cwd, model: "local", effort: "medium", resumed: false });
      return info;
    },
    "sessions/open": ({ session_id }) => sessions.get(session_id)!,
    "sessions/subscribe": ({ session_id, after }) => ({
      events: (logs.get(session_id) ?? []).filter((event) => event.seq > after),
    }),
    "sessions/unsubscribe": () => null,
    "sessions/send": ({ session_id: id, command }) => {
      switch (command.type) {
        case "send_message":
          if (!sessions.get(id)!.preview) change(id, { preview: command.text });
          change(id, { state: "working" });
          emit(id, { type: "turn_started", turn_id: "2" });
          emit(id, { type: "checkpoint_saved", checkpoint: { files: "b", messages: 2 } });
          emit(id, { type: "item_completed", item: { id: `u${Math.random()}`, kind: "user_message", text: command.text, images: 0 } });
          void wait(500).then(() => say(id, "This is a demo, so nothing happens. In the real app, Pony would work on that now.")).then(() => finish(id));
          break;
        case "resolve_approval": {
          emit(id, { type: "approval_resolved", approval_id: command.approval_id, decision: command.decision });
          change(id, { state: "working" });
          const call = { id: "11", kind: "tool_call" as const, tool: "shell", title: "npm test -- route", input: { command: "npm test -- route" }, output: "" };
          if (command.decision.type === "deny") {
            emit(id, { type: "item_completed", item: { ...call, status: "denied" } });
            finish(id);
            break;
          }
          emit(id, { type: "item_started", item: { ...call, status: "running" } });
          void (async () => {
            await wait(900);
            emit(id, { type: "item_completed", item: { ...call, status: "succeeded", output: " ✓ src/map/route.test.ts (2 tests) 4ms\n\n Tests  2 passed (2)\n Preview: http://localhost:5199/" } });
            await say(id, "Both tests pass. Routes show their distance again, and `isLoop` tells you whether a route ends within 30 meters of its start.");
            finish(id);
          })();
          break;
        }
        case "set_mode":
          emit(id, { type: "mode_changed", mode: command.mode });
          break;
        case "configure":
          emit(id, { type: "thread_configured", model: command.model ?? "local", effort: command.effort ?? "medium" });
          break;
        case "rename":
          emit(id, { type: "thread_renamed", name: command.name });
          change(id, { name: command.name });
          break;
        case "interrupt":
          emit(id, { type: "turn_completed", turn_id: "1", status: { type: "interrupted" }, usage, cost_usd: null });
          change(id, { state: "idle" });
          break;
        case "undo":
          emit(id, { type: "files_restored", files: ["src/map/route.ts"], before: "x", conversation: command.conversation, redo: false });
          break;
      }
      return null;
    },
    "sessions/branch": ({ session_id }) => {
      const info = { ...sessions.get(session_id)!, session_id: `b${sessions.size}`, updated_ms: Date.now() };
      sessions.set(info.session_id, info);
      logs.set(info.session_id, (logs.get(session_id) ?? []).map((event) => ({ ...event, thread_id: info.session_id })));
      return info;
    },
    "sessions/archive": () => null,
    "project/info": ({ cwd }) => ({
      cwd,
      model: "local",
      effort: "medium",
      models: ["local", "claude-opus-5-6", "claude-sonnet-5-6", "claude-haiku-5-5"].map((id) => ({ id, name: id, efforts: ["low", "medium", "high", "xhigh", "max"] })),
      skills: [{ name: "release", description: "Makes a release. Use it when someone asks for a new version." }],
      trusted: false,
      sandboxed: true,
      network_blocked: true,
      warnings: [],
    }),
    "workspace/changes": ({ cwd }) => (cwd === WEB ? changes : { ...changes, branch: "main", base: null, files: [] }),
    "workspace/list": ({ path }) => {
      const entry = (name: string, is_folder: boolean, ignored = false): FileEntry => ({ name, path: path ? `${path}/${name}` : name, is_folder, ignored });
      if (path === "") return [entry("node_modules", true, true), entry("src", true), entry("package.json", false), entry("README.md", false)];
      if (path === "src") return [entry("map", true)];
      return path === "src/map" ? [entry("route.ts", false)] : [];
    },
    "workspace/read": ({ path }) => ({ path, size: 100, text: FILES[path] ?? "", version: "1" }),
    "workspace/write": ({ path, text }) => {
      FILES[path] = text;
      return "2";
    },
    "workspace/find": ({ query }) => [...Object.keys(FILES), "src/map/geo.ts", "src/map/route.test.ts"].filter((path) => path.toLowerCase().includes(query.toLowerCase())),
    "workspace/launches": () => [{ name: "dev", command: { program: "npm", args: ["run", "dev"], env: {} }, cwd: "", url: null, source: "package.json" }],
    "terminal/open": ({ cwd, title }) => {
      const terminal = { terminal_id: String(terminals.size + 1), cwd, title: title ?? "PowerShell", text: "" };
      terminals.set(terminal.terminal_id, terminal);
      setTimeout(() => print(terminal.terminal_id, `\x1b[34mPS\x1b[0m ${cwd}> `), 50);
      return terminal;
    },
    "terminal/list": () => [...terminals.values()],
    "terminal/attach": ({ terminal_id }) => ({ text: terminals.get(terminal_id)!.text, end: terminals.get(terminal_id)!.text.length }),
    "terminal/write": ({ terminal_id, text }) => {
      print(terminal_id, text === "\r" ? `\r\n\x1b[34mPS\x1b[0m ${WEB}> ` : text);
      return null;
    },
    "terminal/resize": () => null,
    "terminal/close": () => null,
    "app/pick_folder": () => "C:\\Users\\sam\\projects\\new-idea",
    "app/open_url": ({ url }) => window.open(url),
    "app/reveal": () => null,
    "app/notify": () => null,
    "project/trust": () => null,
    "daemon/retry": () => null,
    "daemon/restart": () => null,
  };
  return {
    call: async (method, params) => (methods[method] as (params: unknown) => any)(params),
    listen: async (listener) => {
      handler = listener;
    },
  };
}
