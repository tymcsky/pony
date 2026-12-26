/** Forgets everything after a while. */
export class Cache {
  #entries = new Map();

  constructor(age) {
    setInterval(() => this.#entries.clear(), age);
  }

  set(key, value) {
    this.#entries.set(key, value);
  }

  get(key) {
    return this.#entries.get(key);
  }
}
