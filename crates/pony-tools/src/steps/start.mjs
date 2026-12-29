// Node loads this before a program that is followed step by step. The work is done by a thread of its own
// (follow.mjs), because a program cannot step through itself.
import { Worker, isMainThread } from "node:worker_threads";

const MAX_WAIT_MS = 5000;

if (isMainThread) {
  const { worker, ...work } = JSON.parse(process.env.PONY_STEPS);
  const ready = new Int32Array(new SharedArrayBuffer(4));
  const options = { workerData: { ...work, ready }, execArgv: [], env: {} };
  new Worker(new URL(worker), options).unref();
  const until = Date.now() + MAX_WAIT_MS;
  // Not a real wait, because the other thread can only reach this one while it does something.
  while (!Atomics.load(ready, 0) && Date.now() < until);
}
