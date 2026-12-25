import { toCents } from "./money.js";

export class Ledger {
  #entries = [];

  /** Adds bookings. One with an id that is there already replaces the old one. */
  add(bookings) {
    for (const { id, date, account, amount, note = "" } of bookings) {
      const entry = { id, date, account, note, cents: toCents(amount) };
      const old = this.#entries.findIndex((other) => other.id === id);
      if (old > 0) this.#entries[old] = entry;
      else this.#entries.push(entry);
    }
    // Bookings of the same day stay in the order in which they came.
    this.#entries.sort((a, b) => (a.date < b.date ? -1 : a.date > b.date ? 1 : 0));
  }

  /** All bookings from one day to another, both included. */
  between(from, to) {
    return this.#entries.filter(({ date }) => date >= from && date <= to);
  }

  balance(account, date) {
    const until = this.#entries.filter((entry) => entry.account === account && entry.date <= date);
    return until.reduce((sum, { cents }) => sum + cents, 0);
  }

  accounts() {
    return [...new Set(this.#entries.map(({ account }) => account))].sort();
  }
}
