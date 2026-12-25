import assert from "node:assert/strict";
import { getEventListeners } from "node:events";
import { setTimeout as sleep } from "node:timers/promises";
import { load, points } from "../../lib/check.mjs";

const { Queue, TimeoutError } = await load("queue.js");
const gate = () => Promise.withResolvers();

await points({
  async "results, errors and the limit"() {
    const queue = new Queue({ limit: 2 });
    let [now, most] = [0, 0];
    const job = (value) => async () => {
      most = Math.max(most, ++now);
      await sleep(5);
      now--;
      return value;
    };
    assert.deepEqual(await Promise.all([1, 2, 3, 4, 5].map((n) => queue.add(job(n)))), [1, 2, 3, 4, 5]);
    assert.equal(most, 2);
    await assert.rejects(queue.add(async () => { throw new Error("no"); }), /no/);
    await assert.rejects(queue.add(() => { throw new Error("at once"); }), /at once/);
    assert.equal(await queue.add(async () => 6), 6);
  },
  async "a job starts after add has returned"() {
    const queue = new Queue({ limit: 1 });
    let returned = false;
    const result = queue.add(async () => returned);
    returned = true;
    assert.equal(await result, true);
  },
  async "priorities"() {
    const queue = new Queue({ limit: 1 });
    const { promise, resolve } = gate();
    const order = [];
    queue.add(() => promise, { priority: 9 });
    await sleep(1);
    const names = [["a", 0], ["b", 5], ["c", 0], ["d", 5], ["e", -1]];
    const all = names.map(([name, priority]) => queue.add(async () => order.push(name), { priority }));
    resolve();
    await Promise.all(all);
    assert.equal(order.join(""), "bdace");
  },
  async "retries with longer and longer waits"() {
    const queue = new Queue({ limit: 1 });
    const times = [];
    const job = async () => {
      times.push(performance.now());
      throw new Error(`try ${times.length}`);
    };
    const failed = assert.rejects(queue.add(job, { retries: 2, delay: 40 }), /try 3/);
    const other = queue.add(async () => times.length);
    await failed;
    assert.equal(await other, 3, "another job took its place meanwhile");
    assert.ok(times[1] - times[0] >= 35 && times[2] - times[1] >= 75, "the waits are too short");
    assert.ok(times[2] - times[1] < 160, "the waits are too long");
  },
  async "a time limit for each try"() {
    const queue = new Queue({ limit: 1 });
    const signals = [];
    const job = (signal) => {
      signals.push(signal);
      return signals.length < 2 ? new Promise(() => {}) : Promise.resolve("ok");
    };
    assert.equal(await queue.add(job, { timeout: 20, retries: 1 }), "ok");
    assert.equal(signals[0].aborted, true);
    assert.equal(signals[1].aborted, false);
    await assert.rejects(queue.add(() => new Promise(() => {}), { timeout: 10 }), TimeoutError);
    assert.equal(queue.running, 0);
  },
  async "aborting a job that waits"() {
    const queue = new Queue({ limit: 1 });
    const { promise, resolve } = gate();
    const control = new AbortController();
    const first = queue.add(() => promise);
    let ran = false;
    const waiting = queue.add(async () => (ran = true), { signal: control.signal });
    await sleep(1);
    control.abort(new Error("changed my mind"));
    await assert.rejects(waiting, /changed my mind/);
    assert.equal(queue.size, 0);
    resolve();
    await first;
    await queue.idle();
    assert.equal(ran, false);
    await assert.rejects(queue.add(async () => (ran = true), { signal: control.signal }), /changed my mind/);
    assert.equal(ran, false);
  },
  async "aborting a job that runs"() {
    const queue = new Queue({ limit: 1 });
    const control = new AbortController();
    let [tries, inner] = [0, undefined];
    const job = (signal) => {
      tries++;
      inner = signal;
      return new Promise(() => {});
    };
    const running = queue.add(job, { signal: control.signal, retries: 3 });
    const next = queue.add(async () => "next");
    await sleep(5);
    control.abort(new Error("stop"));
    await assert.rejects(running, /stop/);
    assert.equal(inner.aborted, true);
    assert.equal(await next, "next");
    assert.equal(tries, 1);
  },
  async "aborting between two tries"() {
    const queue = new Queue({ limit: 1 });
    const control = new AbortController();
    let tries = 0;
    const job = async () => {
      tries++;
      throw new Error("broken");
    };
    const failing = queue.add(job, { signal: control.signal, retries: 5, delay: 60 });
    await sleep(15);
    const start = performance.now();
    control.abort(new Error("enough"));
    await assert.rejects(failing, /enough/);
    assert.ok(performance.now() - start < 30, "it waited for the next try");
    await sleep(80);
    assert.equal(tries, 1);
    assert.equal(queue.running, 0);
  },
  async "pause, resume, size and running"() {
    const queue = new Queue({ limit: 1 });
    const { promise, resolve } = gate();
    const first = queue.add(() => promise);
    const second = queue.add(async () => 2);
    await sleep(1);
    assert.deepEqual([queue.running, queue.size], [1, 1]);
    queue.pause();
    resolve(1);
    assert.equal(await first, 1);
    await sleep(5);
    assert.deepEqual([queue.running, queue.size], [0, 1]);
    queue.resume();
    assert.equal(await second, 2);
  },
  async "idle"() {
    const queue = new Queue({ limit: 2 });
    await queue.idle();
    let ended = 0;
    for (const ms of [5, 15, 10]) queue.add(async () => { await sleep(ms); ended++; });
    queue.add(async () => { ended++; throw new Error("expected"); }).catch(() => {});
    await Promise.all([queue.idle(), queue.idle()]);
    assert.equal(ended, 4);
  },
  async "nothing is left behind"() {
    const queue = new Queue({ limit: 1 });
    const { signal } = new AbortController();
    const timers = () => process.getActiveResourcesInfo().filter((name) => name === "Timeout").length;
    const before = timers();
    await queue.add(async () => 1, { signal, timeout: 60_000 });
    await queue.add(async () => { throw new Error("x"); }, { signal, timeout: 60_000 }).catch(() => {});
    await queue.idle();
    assert.equal(getEventListeners(signal, "abort").length, 0);
    assert.equal(timers(), before);
  },
});
