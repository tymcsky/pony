import { expect, test } from "vitest";
import type { EventEnvelope } from "./api";
import { Incoming } from "./incoming";

const event = (seq: number, thread_id = "a") => ({ thread_id, seq, at_ms: 0, event: { type: "turn_started", turn_id: "1" } }) as EventEnvelope;
const numbers = (events: EventEnvelope[]) => events.map(({ thread_id, seq }) => `${thread_id}${seq}`);

test("live events wait for the earlier ones of their session", async () => {
  const incoming = new Incoming();
  let answer: (events: EventEnvelope[]) => void = () => {};
  const done = incoming.catchUp("a", 0, () => new Promise((resolve) => (answer = resolve)));
  for (const live of [event(3), event(1, "b"), event(4)]) incoming.add(live);
  expect(numbers(incoming.take())).toEqual(["b1"]);
  answer([event(1), event(2), event(3)]);
  await done;
  expect(numbers(incoming.take())).toEqual(["a1", "a2", "a3", "a4"]);
  expect(incoming.take()).toEqual([]);
});

test("a question that fails does not hold up the live events", async () => {
  const incoming = new Incoming();
  await expect(incoming.catchUp("a", 0, () => Promise.reject(new Error("lost")))).rejects.toThrow("lost");
  incoming.add(event(1));
  expect(numbers(incoming.take())).toEqual(["a1"]);
});
