import { beforeAll, expect, test, vi } from "vitest";
import type { Backend, Event, Notification, SessionInfo } from "./api";

const calls: [string, any][] = [];
let notify: (notification: Notification) => void;
let store: typeof import("./store");

const session = (change: Partial<SessionInfo>) =>
  ({ session_id: "s", cwd: "/work", state: "idle", loaded: true, preview: "", ...change }) as SessionInfo;
const changed = (change: Partial<SessionInfo>) => notify({ method: "sessions/changed", params: session(change) });
const event = (thread_id: string, seq: number, event: Event) => notify({ method: "event", params: { thread_id, seq, at_ms: 0, event } });
const drawn = () => vi.waitFor(() => expect(store.useStore.getState().views.s?.lastSeq).toBeGreaterThan(0));

beforeAll(async () => {
  vi.stubGlobal("window", globalThis);
  vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => {} });
  vi.stubGlobal("document", { hidden: true, hasFocus: () => true });
  store = await import("./store");
  const backend = {
    listen: async (handler) => void (notify = handler),
    call: async (method: string, params: any) => {
      calls.push([method, params]);
      if (method === "sessions/open") return session({});
      if (method === "sessions/subscribe") return { events: [] };
      return [];
    },
  } as Backend;
  await store.start(backend);
});

test("a chat goes on after another client had it loaded again", async () => {
  changed({});
  store.openSession("s");
  await vi.waitFor(() => expect(calls.some(([method]) => method === "sessions/subscribe")).toBe(true));
  const agent = { id: "a", name: "Ada", state: "idle" } as never;
  event("s", 5, { type: "agent_changed", agent });
  await drawn();
  store.openAgent("a");
  await vi.waitFor(() => expect(store.useStore.getState().views.a).toBeDefined());

  calls.length = 0;
  changed({ loaded: false });
  expect(calls).toEqual([]);
  changed({ loaded: true });
  await vi.waitFor(() => expect(calls).toHaveLength(2));
  expect(calls).toEqual([
    ["sessions/subscribe", { session_id: "s", after: 5 }],
    ["sessions/subscribe", { session_id: "a", after: 0 }],
  ]);
});

test("a chat that was closed is opened again for a message", async () => {
  changed({ loaded: false });
  calls.length = 0;
  expect(await store.sendTo("s", "Hello")).toBe(true);
  expect(calls.map(([method]) => method)).toEqual(["sessions/open", "sessions/subscribe", "sessions/send"]);
});
