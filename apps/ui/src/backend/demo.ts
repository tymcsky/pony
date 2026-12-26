// Made-up sessions, for working on the interface without Pony behind it.
import type { AgentFiles, AgentInfo, Approval, AwakeStatus, Backend, Changes, Event, EventEnvelope, FileEntry, KeyInfo, Methods, Notification, PhoneStatus, Project, ProjectFile, PullStatus, ScheduledTask, SessionInfo } from "../api";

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

const falcon = (file: string, context: string) => ({
  base_url: "http://127.0.0.1:8080",
  temperature: 1,
  server: { program: "C:\\llama\\llama-server.exe", args: ["-m", `C:\\llama\\models\\${file}`, "--port", "8080", "--jinja", "-c", context, "--parallel", "2", "-ngl", "99", "-fa", "on", "--cache-type-k", "q8_0", "--cache-type-v", "q8_0"] },
});
const VALUES = {
  model: "falcon",
  agents: { max_running: 4 },
  models: {
    falcon: falcon("Falcon-24B-Q4_K_M.gguf", "196608"),
    kestrel: falcon("Kestrel-12B-Q5_K_M.gguf", "131072"),
    cloud: { provider: "openai", base_url: "https://openrouter.ai/api/v1", model: "qwen/qwen3-coder" },
  },
  mcp: {
    docs: { command: "npx", args: ["-y", "@example/docs-server"] },
    tracker: { url: "https://tracker.example.com/mcp", enabled: false },
  },
  permissions: { allow: ["shell(npm test *)"] },
  hooks: [{ event: "turn_end", command: "npm run lint" }],
};
const SETTINGS = 'model = "falcon"\n\n[agents]\nmax_running = 4\n';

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

const PULL: PullStatus = {
  on_main: false,
  problem: null,
  note: null,
  fix: true,
  merge: false,
  fixing: false,
  pull: {
    number: 12,
    title: "Fix the NaN distance of routes",
    url: "https://github.com/example/trailmap/pull/12",
    base: "main",
    state: "failing",
    checks: [
      { name: "test (ubuntu-latest)", state: "failed", url: "https://github.com/example/trailmap/actions/runs/1" },
      { name: "test (windows-latest)", state: "waiting", url: "https://github.com/example/trailmap/actions/runs/1" },
      { name: "lint", state: "passed", url: null },
    ],
  },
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

const file = (path: string, bytes: number, changed_ms: number): ProjectFile => ({ path, name: path.split("/")[1]!, bytes, changed_ms, by_pony: path.startsWith("artifacts/") });
const PLAN = `# Offline tiles

Hikers lose the map when they leave coverage. This plan keeps the tiles of a saved route on the phone.

1. **Store the tiles** of a route in IndexedDB, up to 80 MB for each route.
2. **Download them** when the route is saved, with a bar that shows the progress.
3. **Fall back** to a stored tile when the network does not answer in 2 seconds.

| Step | Files | Tests |
| --- | --- | --- |
| Store | \`src/map/tiles.ts\` | 6 |
| Download | \`src/map/download.ts\` | 4 |
`;
const PROJECT_FILES: Record<string, string> = {
  "artifacts/offline-tiles-plan.md": PLAN,
  "artifacts/route-lengths.csv": "route,meters\nPatscherkofel,12400\nZirbenweg,7100\n",
  "files/brief.md": "# Trailmap\n\nFor people who hike on weekends and do not want an account.\n",
};
let projects: Project[] = [
  {
    id: "trailmap-1",
    name: "Trailmap",
    cwd: WEB,
    instructions: "Trailmap plans day hikes on a map. It is for people who hike on weekends.\n\nUse meters and kilometers. The app has to work without a network, and with one hand.",
    model: null,
    effort: null,
    mode: "accept_edits",
    copy: false,
    created_ms: minutes(60 * 24 * 9),
    folder: "C:\\Users\\sam\\.pony\\projects\\trailmap-1",
    files: [file("files/brief.md", 4_310, minutes(60 * 24 * 9)), file("files/map-style.png", 412_000, minutes(60 * 24 * 8)), file("artifacts/offline-tiles-plan.md", 2_140, minutes(52)), file("artifacts/route-lengths.csv", 880, minutes(60 * 27))],
  },
  { id: "api-1", name: "ledger", cwd: API, created_ms: minutes(60 * 24 * 6), folder: "C:\\Users\\sam\\.pony\\projects\\api-1", files: [] },
];

/** The project of a folder, as the background process makes one. */
function ofFolder(cwd: string): string {
  const known = projects.find((one) => one.cwd === cwd);
  if (known) return known.id;
  const id = `p${Math.random()}`;
  projects = [...projects, { id, name: cwd.split(/[\\/]/).at(-1)!, cwd, created_ms: Date.now(), folder: `C:\\Users\\sam\\.pony\\projects\\${id}`, files: [] }];
  return id;
}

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
const REVIEWED: Event[] = [
  { type: "thread_started", cwd: WEB, model: "local", effort: "medium", resumed: false },
  { type: "turn_started", turn_id: "1" },
  { type: "item_completed", item: { id: "1", kind: "user_message", images: 0, text: "Review the code for routes." } },
  { type: "item_completed", item: { id: "2", kind: "tool_call", tool: "read_file", title: "Read src/map/route.ts", input: { path: "src/map/route.ts" }, status: "succeeded", output: "" } },
  {
    type: "item_completed",
    item: {
      id: "3",
      kind: "tool_call",
      tool: "report_findings",
      title: "Review: 4 findings",
      status: "succeeded",
      output: "",
      input: {
        findings: [
          { title: "The distance leaves out the way back of a loop", detail: "For a route that `isLoop` accepts, the last and the first point can be 30 meters apart. The sum ends at the last point, so the length is too short.\n\nAdd the distance from the last point to the first one.", severity: "high", path: "src/map/route.ts", line: 9, code: "export function distance(points: Point[]): number {" },
          { title: "A route with thousands of points blocks the page", detail: "The sum is computed again each time the map moves. Keep it with the route.", severity: "medium", path: "src/map/route.ts", line: 11, code: "for (let i = 0; i < points.length - 1; i++) {" },
          { title: "A route without a name shows as an empty line", detail: "`name` can be an empty string after an import. Show the date in that case.", severity: "low", path: "src/map/route.ts", line: 4, code: "name: string | null;" },
          { title: "The import has no test for a broken file", detail: "A file that ends in the middle of a point throws, and the page stays empty.", severity: "medium", path: "src/import/gpx.ts", line: 48 },
        ],
      },
    },
  },
  { type: "item_completed", item: { id: "4", kind: "agent_message", text: "The most serious one makes loops too short. I did not look at the files for the map tiles." } },
  { type: "turn_completed", turn_id: "1", status: { type: "completed" }, usage, cost_usd: null },
];
const PLANNED: Event[] = [
  { type: "thread_started", cwd: WEB, model: "local", effort: "medium", resumed: false },
  { type: "turn_started", turn_id: "1" },
  { type: "item_completed", item: { id: "1", kind: "user_message", images: 0, text: "Plan how saved routes can keep their map offline. Follow @brief.md" } },
  { type: "item_completed", item: { id: "2", kind: "tool_call", tool: "read_file", title: "Read brief.md", input: { path: "brief.md" }, status: "succeeded", output: "" } },
  { type: "item_completed", item: { id: "3", kind: "tool_call", tool: "save_artifact", title: "Save offline-tiles-plan.md", input: { name: "offline-tiles-plan.md" }, status: "succeeded", output: "Saved." } },
  { type: "item_completed", item: { id: "4", kind: "agent_message", text: "The plan has three steps. The tiles of a route stay below 80 MB, so a phone has room for about ten routes. I start with storing them." } },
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

let computer: string | null = new URLSearchParams(location.hash.slice(1)).get("phone") === "new" ? null : "STUDIO-PC";
let phones: PhoneStatus = {
  enabled: true,
  reachable: true,
  problem: null,
  phones: [{ id: "a1", name: "Pixel 9", paired_ms: Date.now() - 9e7, seen_ms: Date.now() - 4e6, connected: false }],
};

let awake: AwakeStatus = { enabled: false, problem: null };

let tasks: ScheduledTask[] = [
  {
    id: "t1",
    task: { name: "Look for outdated packages", prompt: "Look for packages that have a newer version, and say which updates are safe.", cwd: WEB, when: { type: "daily", time: "09:00", days: ["mon", "tue", "wed", "thu", "fri"] }, model: null, effort: null, mode: "ask", copy: false, start_model: false },
    enabled: true,
    next_ms: Date.now() + 5e7,
    waits: null,
    runs: [
      { at_ms: Date.now() - 1e7, session_id: "s3", problem: null },
      { at_ms: Date.now() - 1e8, session_id: null, problem: "there is no folder C:\\Users\\sam\\projects\\trailmap" },
    ],
  },
  {
    id: "t2",
    task: { name: "Review the last changes", prompt: "Review what changed since yesterday.", cwd: API, when: { type: "every", minutes: 720 }, model: "kestrel", effort: null, mode: "auto", copy: true, start_model: false },
    enabled: true,
    next_ms: Date.now() + 2e7,
    waits: "The model kestrel does not run.",
    runs: [],
  },
];

export function demo(): Backend {
  let handler: (notification: Notification) => void = () => {};
  const sessions = new Map(
    [
      session("s1", WEB, "Fix the NaN route distance", { project: "trailmap-1", github: PULL, state: "needs_you", updated_ms: minutes(1), agents: [], background: [{ id: 1, title: "npm run dev" }] }),
      session("s2", WEB, "Offline tiles for saved routes", { project: "trailmap-1", state: "working", updated_ms: minutes(4), agents }),
      session("s3", WEB, "Move the map to vector tiles", { project: "trailmap-1", updated_ms: minutes(60 * 26) }),
      ...["Show the height of a route", "Share a route as a link", "Write the notes for version 2", "Show the weather along a route", "Print a route on one page"].map((name, at) => session(`o${at}`, WEB, name, { project: "trailmap-1", updated_ms: minutes(60 * 24 * (at + 2)) })),
      session("s4", API, "Import bank statements from CSV", { project: "api-1", updated_ms: minutes(60 * 3) }),
      session("s5", API, "Round amounts to cents", { project: "api-1", updated_ms: minutes(60 * 24 * 6), loaded: false }),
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
  for (const event of PLANNED) emit("s2", event, false);
  for (const event of REVIEWED) emit("s3", event, false);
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

  const settings = () => ({ path: "C:\\Users\\sam\\.pony\\config.toml", text: SETTINGS, version: "1", values: structuredClone(values), problem: null });
  const values: Record<string, any> = structuredClone(VALUES);
  let keys: KeyInfo[] = [
    { service: "anthropic", source: { type: "variable", name: "ANTHROPIC_API_KEY" } },
    { service: "openai", source: { type: "none" } },
    { service: "server https://openrouter.ai/api/v1", source: { type: "saved" } },
  ];
  let agentFiles: AgentFiles = {
    agents: [{ file: "C:\\Users\\sam\\.pony\\agents\\reviewer.md", name: "reviewer", description: "Reviews a change before it is committed", instructions: "Look for mistakes in the logic and for missing tests.", model: null, tools: ["read_file", "grep", "glob"], editable: true }],
    warnings: [],
  };
  let running = "falcon";
  let loading = false;

  const methods: { [M in keyof Methods]: (params: Methods[M][0]) => Methods[M][1] | Promise<Methods[M][1]> } = {
    "sessions/list": () => [...sessions.values()],
    "sessions/start": ({ cwd, mode, project }) => {
      const info = session(`n${sessions.size}`, cwd, "", { mode: mode ?? "ask", project: project ?? ofFolder(cwd), updated_ms: Date.now(), context_tokens: 0 });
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
          if (!sessions.get(id)!.preview) change(id, { preview: [...command.text].slice(0, 80).join("") });
          change(id, { state: "working" });
          emit(id, { type: "turn_started", turn_id: `t${Math.random()}` });
          emit(id, { type: "checkpoint_saved", checkpoint: { files: "b", messages: 2 } });
          emit(id, { type: "item_completed", item: { id: `u${Math.random()}`, kind: "user_message", text: command.text, images: command.images?.length ?? 0, files: command.files?.map(({ name }) => name) } });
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
            await wait(700);
            emit(id, {
              type: "suggested",
              next: "Commit this and open a pull request",
              tasks: [
                { title: "Handle routes without points", prompt: "In src/map/geo.ts, bounds() reads points[0] without a check, so the map crashes for a route that has no points. Return null there, handle that in src/map/view.ts, and add a test." },
                { title: "Correct the setup steps", prompt: "README.md says to start the app with npm start, but package.json only has a dev script. Correct the README." },
              ],
            });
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
        case "mark_finding":
          emit(id, { ...command, type: "finding_marked" });
          break;
        case "interrupt":
          emit(id, { type: "turn_completed", turn_id: "1", status: { type: "interrupted" }, usage, cost_usd: null });
          change(id, { state: "idle" });
          break;
        case "undo":
          emit(id, { type: "files_restored", files: ["src/map/route.ts"], before: "x", conversation: command.conversation, redo: false });
          break;
        case "go_back": {
          const { turn_id, files, conversation } = command;
          emit(id, { type: "files_restored", files: files ? ["src/map/route.ts"] : [], before: files ? "x" : "", conversation, redo: false, turn_id });
          break;
        }
      }
      return null;
    },
    "sessions/output": ({ seen }) => {
      const lines = Array.from({ length: 6 + (Math.floor(Date.now() / 3000) % 40) }, (_, at) => `12:0${at % 10}:14 [vite] hmr update /src/map/route.ts`);
      const text = `\n  VITE v8.4.5  ready in 312 ms\n\n  ➜  Local:   http://localhost:5173/\n\n${lines.join("\n")}\n`;
      return { text: seen === text.length ? null : text, printed: text.length, is_cut: false, end: null };
    },
    "sessions/context": () => ({
      used: 18_840,
      limit: 65_536,
      parts: [
        { name: "Files that Pony read", tokens: 7_410 },
        { name: "Tools", tokens: 4_260 },
        { name: "Pony's instructions", tokens: 3_100 },
        { name: "Files that Pony changed", tokens: 1_620 },
        { name: "Project instructions", tokens: 1_180 },
        { name: "Pony's answers", tokens: 760 },
        { name: "Pony's thoughts", tokens: 420 },
        { name: "Your messages", tokens: 90 },
      ],
    }),
    "sessions/branch": ({ session_id }) => {
      const info = { ...sessions.get(session_id)!, session_id: `b${sessions.size}`, updated_ms: Date.now() };
      sessions.set(info.session_id, info);
      logs.set(info.session_id, (logs.get(session_id) ?? []).map((event) => ({ ...event, thread_id: info.session_id })));
      return info;
    },
    "sessions/archive": () => null,
    "sessions/move": ({ session_ids, project }) => {
      for (const id of session_ids) sessions.set(id, { ...sessions.get(id)!, project });
      return null;
    },
    "projects/list": () => projects,
    "projects/save": ({ id, project }) => {
      const before = projects.find((one) => one.id === id);
      const saved: Project = { ...(before ?? { id: `p${Math.random()}`, created_ms: Date.now(), folder: "C:\\Users\\sam\\.pony\\projects\\new", files: [] }), ...project };
      projects = before ? projects.map((one) => (one.id === id ? saved : one)) : [...projects, saved];
      return saved;
    },
    "projects/delete": ({ id }) => {
      projects = projects.filter((one) => one.id !== id);
      for (const [key, info] of sessions) if (info.project === id) sessions.set(key, { ...info, archived: true });
      return null;
    },
    "projects/add_file": ({ id, file: { name, data } }) => {
      const added = file(`files/${name}`, Math.round(data.length * 0.75), Date.now());
      PROJECT_FILES[added.path] = atob(data);
      projects = projects.map((one) => (one.id === id ? { ...one, files: [added, ...one.files.filter(({ path }) => path !== added.path)] } : one));
      return projects.find((one) => one.id === id)!;
    },
    "projects/delete_file": ({ id, path }) => {
      projects = projects.map((one) => (one.id === id ? { ...one, files: one.files.filter((file) => file.path !== path) } : one));
      return projects.find((one) => one.id === id)!;
    },
    "pulls/look": ({ session_id }) => sessions.get(session_id)?.github ?? null,
    "pulls/follow": ({ session_id, ...choice }) => {
      const github = { ...sessions.get(session_id)!.github!, ...choice };
      change(session_id, { github });
      return github;
    },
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
    "settings/read": () => settings(),
    "settings/change": ({ changes }) => {
      for (const { path, value } of changes) {
        const parents = path.slice(0, -1);
        const table = parents.reduce<Record<string, any>>((table, name) => (table[name] ??= {}), values);
        if (value === null) delete table[path.at(-1)!];
        else table[path.at(-1)!] = value;
      }
      return settings();
    },
    "settings/write": () => settings(),
    "settings/keys": () => keys,
    "settings/save_key": ({ service, key }) => {
      keys = keys.map((info) => (info.service === service ? { service, source: { type: key ? "saved" : "none" } } : info));
      return keys;
    },
    "settings/check_server": async ({ base_url }) => {
      await wait(400);
      if (base_url?.includes(":11434")) return { models: ["qwen3:14b", "gemma3:12b"], context: null, slots: null };
      if (/:(1234|8000)\b/.test(base_url ?? "")) throw new Error(`Nothing answers at ${base_url}.`);
      return { models: ["qwen/qwen3-coder", "z-ai/glm-5"], context: 98_304, slots: 2 };
    },
    "settings/check_mcp": () => wait(600).then(() => ["search_docs", "read_page"]),
    "settings/mcp_sign_in": () => wait(1500),
    "settings/mcp_sign_out": () => null,
    "settings/agents": () => agentFiles,
    "settings/save_agent": ({ file, agent }) => {
      const saved = { ...agent, file: file ?? `C:\\Users\\sam\\.pony\\agents\\${agent.name}.md`, editable: true };
      agentFiles = { warnings: [], agents: [...agentFiles.agents.filter((one) => one.file !== saved.file), saved] };
      return agentFiles;
    },
    "settings/delete_agent": ({ file }) => {
      agentFiles = { warnings: [], agents: agentFiles.agents.filter((one) => one.file !== file) };
      return agentFiles;
    },
    "local/status": () => ({
      models: Object.entries<any>(values.models)
        .filter(([, model]) => model.server)
        .map(([name, { base_url: url }]) => {
          const state = name !== running ? "stopped" : loading ? "starting" : "running";
          return { name, url, state, context: state === "running" ? 98_304 : null, slots: state === "running" ? 2 : null, offers: null };
        }),
      llama_server: "C:\\llama\\llama-server.exe",
      gpu: { name: "NVIDIA GeForce RTX 4080", used_mb: running ? 14_890 : 1_310, total_mb: 16_376 },
    }),
    "local/start": async ({ name }) => {
      running = name;
      loading = true;
      setTimeout(() => (loading = false), 2500);
    },
    "local/stop": () => {
      running = "";
    },
    "local/log": () => "llama_model_loader: loaded meta data\nsrv  update_slots: all slots are idle",
    "local/files": () => [{ name: "Harrier-9B-Q4_K_M.gguf", path: "C:\\llama\\models\\Harrier-9B-Q4_K_M.gguf", bytes: 5_900_000_000 }],
    "local/read_command": () => ({
      name: "qwen3:14b",
      table: { base_url: "http://127.0.0.1:11434/v1", provider: "openai", model: "qwen3:14b", context_tokens: 32_768, server: { program: "ollama", args: ["serve"], env: { OLLAMA_CONTEXT_LENGTH: "32768" } } },
      notes: ["If Ollama runs already, Pony uses it as it is. Then set the context length in Ollama's own settings to the same."],
    }),
    "workspace/changes": ({ cwd }) => (cwd === WEB ? changes : { ...changes, branch: "main", base: null, files: [] }),
    "workspace/list": ({ path }) => {
      const entry = (name: string, is_folder: boolean, ignored = false): FileEntry => ({ name, path: path ? `${path}/${name}` : name, is_folder, ignored });
      if (path === "") return [entry("node_modules", true, true), entry("src", true), entry("package.json", false), entry("README.md", false)];
      if (path === "src") return [entry("map", true)];
      return path === "src/map" ? [entry("route.ts", false)] : [];
    },
    "workspace/read": ({ path }) => ({ path, size: 100, text: PROJECT_FILES[path] ?? FILES[path] ?? "", version: "1" }),
    "workspace/write": ({ path, text }) => {
      FILES[path] = text;
      return "2";
    },
    "workspace/find": ({ query }) => [...Object.keys(FILES), "src/map/geo.ts", "src/map/route.test.ts"].filter((path) => path.toLowerCase().includes(query.toLowerCase())),
    "workspace/launches": () => [{ name: "dev", command: { program: "npm", args: ["run", "dev"], env: {} }, cwd: "", url: null, source: "package.json" }],
    "editor/list": () => [
      { id: "vscode", name: "VS Code" },
      { id: "notepad++", name: "Notepad++" },
      { id: "notepad", name: "Notepad" },
    ],
    "editor/open": () => null,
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
    "app/pick_file": () => "C:\\llama\\models\\Harrier-9B-Q4_K_M.gguf",
    "app/open_url": ({ url }) => window.open(url),
    "app/open_file": () => null,
    "app/reveal": () => null,
    "app/notify": () => null,
    "app/start_at_login": () => null,
    "app/state": () => ({ connected: true, computer }),
    "app/pair": () => wait(600).then(() => ({ connected: true, computer: (computer = "STUDIO-PC") })),
    "app/unpair": () => ({ connected: false, computer: (computer = null) }),
    "app/scan": () => "pony://pair/demo",
    "app/allow_notifications": () => null,
    "app/notification_settings": () => null,
    "app/copy": ({ text }) => navigator.clipboard.writeText(text),
    "app/theme": () => null,
    "app/background": () => false,
    "app/allow_background": () => null,
    "phones/status": () => phones,
    "phones/enable": ({ enabled }) => (phones = { ...phones, enabled, reachable: enabled }),
    "phones/pair": () => ({ link: "pony://pair/demo", code: Array.from({ length: 41 }, (_, y) => Array.from({ length: 41 }, (_, x) => ((x * 7 + y * 13 + x * y) % 3 ? "0" : "1")).join("")), expires_ms: Date.now() + 300_000 }),
    "phones/remove": ({ id }) => (phones = { ...phones, phones: phones.phones.filter((phone) => phone.id !== id) }),
    "awake/status": () => awake,
    "awake/enable": ({ enabled }) => (awake = { ...awake, enabled }),
    "schedule/list": () => tasks,
    "schedule/save": ({ id, task }) => {
      const before = tasks.find((one) => one.id === id);
      const saved = { id: id ?? `t${Math.random()}`, enabled: true, next_ms: Date.now() + 5e7, waits: null, runs: before?.runs ?? [], task };
      return (tasks = before ? tasks.map((one) => (one.id === id ? saved : one)) : [...tasks, saved]);
    },
    "schedule/enable": ({ id, enabled }) => (tasks = tasks.map((one) => (one.id === id ? { ...one, enabled, next_ms: enabled ? Date.now() + 5e7 : null, waits: null } : one))),
    "schedule/run": ({ id }) => (tasks = tasks.map((one) => (one.id === id ? { ...one, waits: null, runs: [{ at_ms: Date.now(), session_id: "s2", problem: null }, ...one.runs] } : one))),
    "schedule/delete": ({ id }) => (tasks = tasks.filter((one) => one.id !== id)),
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
