// Which models work without sub-agents. The engine decides this in the same way when a session runs.
import type { Table } from "./settings";

/** A model that Pony can start, as far as it matters here. */
type Local = { name: string; state: string };

/** Where a model is. One server can have both APIs, and only one of them has the version in its address. */
function serverOf(values: Table, name: string): string {
  const own: Table | undefined = values.models?.[name];
  const { base_url, provider } = own?.provider || own?.base_url ? own : values;
  return base_url ? base_url.replace(/\/+$/, "").replace(/\/v1$/, "") : (provider ?? "anthropic");
}

/** The settings that turn sub-agents off for a model, by their name. */
function offFor(values: Table, model: string, local: Local[]): string | undefined {
  const models: Record<string, Table> = values.models ?? {};
  const name = models[model] ? model : Object.keys(models).find((name) => models[name]!.model === model);
  if (name) return models[name]!.sub_agents === false ? name : undefined;
  // A name without settings, such as "local", stands for whatever the default server has loaded.
  const loaded = local.find(({ name, state }) => state === "running" && serverOf(values, name) === serverOf(values, model));
  return loaded && models[loaded.name]?.sub_agents === false ? loaded.name : undefined;
}

/** The model that keeps Pony from starting sub-agents in a new session, if there is one. */
export function worksAlone(values: Table, local: Local[] = []): string | undefined {
  const main: string = values.model ?? "";
  const sub: string = values.agents?.model || main;
  const share = serverOf(values, sub) === serverOf(values, main);
  return offFor(values, sub, local) ?? (share ? offFor(values, main, local) : undefined);
}
