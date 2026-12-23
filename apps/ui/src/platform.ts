/** The channel to the app on a phone, which puts it into its page. */
export interface PhoneChannel {
  postMessage(text: string): void;
  onmessage: ((event: { data: string }) => void) | null;
}

export const phoneChannel = (globalThis as { ponyPhone?: PhoneChannel }).ponyPhone;

/**
 * Whether this is the app on a phone. It has the same interface, without what only makes sense on
 * the computer where Pony runs. For working on it, a browser takes `#phone`.
 */
export const isPhone =
  !!phoneChannel || (typeof location !== "undefined" && new URLSearchParams(location.hash.slice(1)).has("phone"));

declare const __VERSION__: string;
/** Differs for each commit that the app is built from. */
export const VERSION = __VERSION__;
