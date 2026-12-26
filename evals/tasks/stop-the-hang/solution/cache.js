/** Forgets everything after a while. */
export class Cache {
  #entries = new Map();

  constructor(age) {
    // The cache alone is no reason to keep the program running.
    setInterval(() => this.#entries.clear(), age).unref();
  }

  set(key, value) {
    this.#entries.set(key, value);
  }

  get(key) {
    return this.#entries.get(key);
  }
}
