import { expect, test } from "vitest";
import { Lookup } from "./lookup";

test("an answer that comes after the user stopped does not count", async () => {
  const lookup = new Lookup();
  const late = lookup.ask(async () => ["a.txt"]);
  expect(lookup.stop()).toBe(true);
  expect(await late).toBeUndefined();
  expect(lookup.stop()).toBe(false);
  expect(await lookup.ask(async () => ["b.txt"])).toEqual(["b.txt"]);
  expect(lookup.stop()).toBe(false);
});

test("only the answer to the latest question counts", async () => {
  const lookup = new Lookup();
  const first = lookup.ask(() => new Promise((resolve) => setTimeout(() => resolve("first"), 5)));
  expect(await lookup.ask(async () => "second")).toBe("second");
  expect(await first).toBeUndefined();
});
