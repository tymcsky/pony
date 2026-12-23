import { isTauri } from "@tauri-apps/api/core";
import type { Backend } from "../api";
import { phoneChannel } from "../platform";
import { phone } from "./phone";
import { socket } from "./socket";
import { tauri } from "./tauri";

/** The app talks to its own window. A browser needs an address, or shows made-up sessions. */
export async function connect(): Promise<Backend> {
  if (isTauri()) return tauri();
  if (phoneChannel) return phone(phoneChannel);
  const address = new URLSearchParams(location.hash.slice(1)).get("connect");
  if (address) return socket(address);
  if (import.meta.env.DEV) return (await import("./demo")).demo();
  throw new Error("Open Pony from its desktop app.");
}
