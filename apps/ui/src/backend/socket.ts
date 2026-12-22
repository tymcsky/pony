import type { Backend, Notification } from "../api";

/** JSON-RPC over a WebSocket, for running the interface in a browser. */
export function socket(address: string): Backend {
  const waiting = new Map<number, { resolve: (value: any) => void; reject: (error: any) => void }>();
  let handler: (notification: Notification) => void = () => {};
  let next = 1;
  let connection: WebSocket;
  return {
    listen(listener) {
      handler = listener;
      return new Promise((resolve, reject) => {
        connection = new WebSocket(address);
        connection.onopen = () => resolve();
        connection.onerror = () => reject(new Error(`Cannot connect to ${new URL(address).host}.`));
        connection.onclose = () => {
          handler({ method: "connection", params: { connected: false } });
          for (const call of waiting.values()) call.reject(new Error("The connection was lost."));
          waiting.clear();
        };
        connection.onmessage = (event) => {
          const message = JSON.parse(event.data);
          const call = waiting.get(message.id);
          if (!call) return handler(message);
          waiting.delete(message.id);
          if (message.error) call.reject(new Error(message.error.message));
          else call.resolve(message.result);
        };
      });
    },
    call(method, params) {
      const id = next++;
      return new Promise((resolve, reject) => {
        waiting.set(id, { resolve, reject });
        connection.send(JSON.stringify({ jsonrpc: "2.0", id, method, params }));
      });
    },
  };
}
