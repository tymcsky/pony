// The events of sessions that have arrived, but are not drawn yet.
import type { EventEnvelope } from "./api";

/**
 * Live events of a session can arrive before the answer that has its earlier ones. They wait for
 * it, because a view only goes forward, and would leave out what comes later but happened before.
 */
export class Incoming {
  private events: EventEnvelope[] = [];
  /** How many answers are on their way, by session. */
  private asked = new Map<string, number>();

  add(event: EventEnvelope) {
    this.events.push(event);
  }

  /** Asks for all events of a session after this one, and puts them before the live ones. */
  async catchUp(id: string, after: number, ask: () => Promise<EventEnvelope[]>) {
    this.asked.set(id, (this.asked.get(id) ?? 0) + 1);
    try {
      const earlier = await ask();
      const last = earlier.at(-1)?.seq ?? after;
      this.events = [...earlier, ...this.events.filter((event) => event.thread_id !== id || event.seq > last)];
    } finally {
      const left = this.asked.get(id)! - 1;
      if (left > 0) this.asked.set(id, left);
      else this.asked.delete(id);
    }
  }

  /** The events that can be drawn now. */
  take(): EventEnvelope[] {
    const ready = this.events.filter((event) => !this.asked.has(event.thread_id));
    this.events = this.events.filter((event) => this.asked.has(event.thread_id));
    return ready;
  }
}
