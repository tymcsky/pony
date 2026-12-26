import { Cache } from "./cache.js";

const cache = new Cache(60_000);

export async function report(names) {
  for (const name of names) cache.set(name, name.toUpperCase());
  return names.toSorted().map((name) => cache.get(name)).join(",");
}
