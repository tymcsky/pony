export class TimeoutError extends Error {
  name = "TimeoutError";
}

export class Queue {
  #limit;
  #waiting = [];
  #running = 0;
  #paused = false;
  #idle = [];

  constructor({ limit }) {
    this.#limit = limit;
  }

  get size() {
    return this.#waiting.length;
  }

  get running() {
    return this.#running;
  }

  add(job, { priority = 0, signal, ...options } = {}) {
    if (signal?.aborted) return Promise.reject(signal.reason);
    const { promise, resolve, reject } = Promise.withResolvers();
    const stop = new AbortController();
    const entry = { priority };
    const end = (settle, value) => {
      signal?.removeEventListener("abort", onAbort);
      settle(value);
      if (entry.started) this.#running--;
      else this.#waiting.splice(this.#waiting.indexOf(entry), 1);
      this.#next();
    };
    const onAbort = () => {
      stop.abort(signal.reason);
      end(reject, signal.reason);
    };
    signal?.addEventListener("abort", onAbort);
    entry.start = async () => {
      try {
        const value = await attempts(job, options, stop.signal);
        if (!stop.signal.aborted) end(resolve, value);
      } catch (error) {
        if (!stop.signal.aborted) end(reject, error);
      }
    };
    const after = this.#waiting.findIndex((other) => other.priority < priority);
    this.#waiting.splice(after < 0 ? this.#waiting.length : after, 0, entry);
    queueMicrotask(() => this.#next());
    return promise;
  }

  pause() {
    this.#paused = true;
  }

  resume() {
    this.#paused = false;
    this.#next();
  }

  idle() {
    if (!this.#running && !this.#waiting.length) return Promise.resolve();
    return new Promise((resolve) => this.#idle.push(resolve));
  }

  #next() {
    while (!this.#paused && this.#running < this.#limit && this.#waiting.length) {
      const entry = this.#waiting.shift();
      entry.started = true;
      this.#running++;
      entry.start();
    }
    if (!this.#running && !this.#waiting.length) {
      for (const resolve of this.#idle.splice(0)) resolve();
    }
  }
}

async function attempts(job, { retries = 0, delay = 0, timeout }, stop) {
  for (let attempt = 0; ; attempt++) {
    try {
      return await once(job, timeout, stop);
    } catch (error) {
      if (attempt >= retries || stop.aborted) throw error;
    }
    await pause(delay * 2 ** attempt, stop);
  }
}

async function once(job, timeout, stop) {
  const own = new AbortController();
  const { promise, reject } = Promise.withResolvers();
  const onStop = () => {
    own.abort(stop.reason);
    reject(stop.reason);
  };
  stop.addEventListener("abort", onStop);
  const timer =
    timeout === undefined
      ? undefined
      : setTimeout(() => {
          const error = new TimeoutError(`The job took longer than ${timeout} ms.`);
          own.abort(error);
          reject(error);
        }, timeout);
  try {
    return await Promise.race([(async () => job(own.signal))(), promise]);
  } finally {
    clearTimeout(timer);
    stop.removeEventListener("abort", onStop);
  }
}

function pause(ms, stop) {
  return new Promise((resolve, reject) => {
    const onStop = () => {
      clearTimeout(timer);
      reject(stop.reason);
    };
    const timer = setTimeout(() => {
      stop.removeEventListener("abort", onStop);
      resolve();
    }, ms);
    stop.addEventListener("abort", onStop);
  });
}
