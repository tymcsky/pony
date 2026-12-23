import { rpc } from "./rpc";

/** Over a WebSocket, for running the interface in a browser. */
export const socket = (address: string) =>
  rpc(
    (receive, lost) =>
      new Promise((resolve, reject) => {
        const connection = new WebSocket(address);
        connection.onopen = () => resolve((text) => connection.send(text));
        connection.onerror = () => reject(new Error(`Cannot connect to ${new URL(address).host}.`));
        connection.onclose = lost;
        connection.onmessage = (event) => receive(event.data);
      }),
  );
