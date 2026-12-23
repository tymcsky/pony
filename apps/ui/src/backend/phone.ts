import type { PhoneChannel } from "../platform";
import { rpc } from "./rpc";

/** The app on a phone passes everything on to the computer. */
export const phone = (channel: PhoneChannel) =>
  rpc(async (receive) => {
    channel.onmessage = (event) => receive(event.data);
    return (text) => channel.postMessage(text);
  });
