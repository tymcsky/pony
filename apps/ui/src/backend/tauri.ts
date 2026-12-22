import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Backend, Notification } from "../api";

export function tauri(): Backend {
  return {
    call: (method, params) => invoke("call", { method, params }),
    async listen(handler) {
      await listen<Notification>("notification", (event) => handler(event.payload));
      // Nothing that happens from here on is missed.
      await invoke("ready");
    },
  };
}
