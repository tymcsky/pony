import { useEffect } from "react";
import { create } from "zustand";
import type { AgentFiles, KeyInfo, LocalModel, LocalStatus, SettingChange, SettingsInfo } from "./api";
import { at, type Path, type Table } from "./settings";
import { attempt, call, markSettingsChanged } from "./store";

interface State {
  info: SettingsInfo | null;
  keys: KeyInfo[];
  local: LocalStatus | null;
  agents: AgentFiles | null;
}

export const useSettings = create<State>(() => ({ info: null, keys: [], local: null, agents: null }));
const set = useSettings.setState;

const none: Table = {};
/** What is set in the user's file. */
export const useValues = (): Table => useSettings((state) => state.info?.values ?? none);

export async function loadSettings() {
  const info = await attempt(() => call("settings/read", {}));
  if (info) set({ info });
  const keys = await call("settings/keys", {}).catch(() => []);
  set({ keys });
}

// One change after the other, or the second one would be based on an old file.
let last: Promise<unknown> = Promise.resolve();
function next<T>(work: () => Promise<T>): Promise<T | undefined> {
  const result = last.then(() => attempt(work));
  last = result;
  return result;
}

/** Returns whether it worked. If not, the user was told why. */
export async function change(changes: SettingChange[]): Promise<boolean> {
  const info = await next(async () => {
    // A single setting can be changed no matter what else changed in the file.
    const { version } = await call("settings/read", {});
    return call("settings/change", { version, changes });
  });
  return changed(info);
}

/** Replaces the whole text, unless somebody else changed the file. */
export async function writeSettings(version: string, text: string): Promise<boolean> {
  return changed(await next(() => call("settings/write", { version, text })));
}

async function changed(info: SettingsInfo | undefined): Promise<boolean> {
  if (!info) return false;
  markSettingsChanged();
  set({ info });
  void loadLocal();
  const keys = await call("settings/keys", {}).catch(() => undefined);
  if (keys) set({ keys });
  return true;
}

/** One setting, and a function that changes it. */
export function useSetting(...path: Path): [any, (value: unknown) => Promise<boolean>] {
  const values = useValues();
  return [at(values, path), (value) => change([{ path, value: value === "" ? null : value }])];
}

export async function saveKey(service: string, key: string | null): Promise<boolean> {
  const keys = await attempt(() => call("settings/save_key", { service, key }));
  if (!keys) return false;
  markSettingsChanged();
  set({ keys });
  return true;
}

export async function loadLocal() {
  try {
    set({ local: await call("local/status", {}) });
  } catch {
    // The next round tries again.
  }
}

/** Keeps the state of the local models up to date while something shows it. */
export function useLocal(rate: number): LocalStatus | null {
  const local = useSettings((state) => state.local);
  const starting = !!local?.models.some(({ state }) => state === "starting");
  useEffect(() => {
    let timer: number;
    let gone = false;
    const round = async () => {
      if (!document.hidden) await loadLocal();
      if (!gone) timer = window.setTimeout(round, starting ? 1000 : rate);
    };
    void round();
    return () => {
      gone = true;
      clearTimeout(timer);
    };
  }, [rate, starting]);
  return local;
}

export async function startModel(name: string) {
  // It can take a moment until the other one is gone.
  const { local } = useSettings.getState();
  const models = local?.models.map((model) => (model.name === name ? { ...model, state: "starting" as const, problem: null } : model));
  if (local && models) set({ local: { ...local, models } });
  await attempt(() => call("local/start", { name }));
  await loadLocal();
}

export async function stopModel(name: string) {
  await attempt(() => call("local/stop", { name }));
  await loadLocal();
}

/** What has to stop before a model can start. */
export function inTheWay(model: LocalModel, all: LocalModel[]): string | null {
  const other = all.find(({ name, url, state }) => name !== model.name && url === model.url && state !== "stopped");
  return other?.name ?? model.instead ?? null;
}

export async function loadAgents(cwd: string | null) {
  const agents = await attempt(() => call("settings/agents", { cwd }));
  if (agents) set({ agents });
}
