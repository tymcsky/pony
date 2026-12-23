import type { Backend, Notification } from "../api";

/** A way to send text, once it is open. */
type Send = (text: string) => void;

/** JSON-RPC over a channel for text. `open` gets what takes each text, and what to do at the end. */
export function rpc(open: (receive: (text: string) => void, lost: () => void) => Promise<Send>): Backend {
  const waiting = new Map<number, { resolve: (value: any) => void; reject: (error: Error) => void }>();
  let handler: (notification: Notification) => void = () => {};
  let send: Send = () => {};
  let next = 1;
  const receive = (text: string) => {
    const message = JSON.parse(text);
    const call = waiting.get(message.id);
    if (!call) {
      // An answer that nobody waits for is from before the page was loaded again.
      if (message.method) handler(message);
      return;
    }
    waiting.delete(message.id);
    if (message.error) call.reject(new Error(message.error.message));
    else call.resolve(message.result);
  };
  const lost = () => {
    handler({ method: "connection", params: { connected: false } });
    for (const call of waiting.values()) call.reject(new Error("The connection was lost."));
    waiting.clear();
  };
  return {
    async listen(listener) {
      handler = listener;
      send = await open(receive, lost);
    },
    call(method, params) {
      const id = next++;
      return new Promise((resolve, reject) => {
        waiting.set(id, { resolve, reject });
        send(JSON.stringify({ jsonrpc: "2.0", id, method, params }));
      });
    },
  };
}
