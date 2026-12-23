import { expect, test } from "vitest";
import { currentLine, findingsOf, fixMessage, keyOf, nextOpen } from "./review";

const reported = findingsOf("c", {
  findings: [
    { title: " Off by one ", detail: "Stops late.", severity: "high", path: ".\\src\\a.ts", line: 3, code: "  i <= n" },
    { title: "No test", detail: "None.", severity: "low", path: "" },
  ],
});

test("the agent learns what to fix", () => {
  expect(fixMessage(reported.slice(0, 1))).toBe("Fix this finding of your review:\n\n`src/a.ts:3`: Off by one\nStops late.");
  expect(fixMessage(reported)).toBe(
    "Fix these findings of your review:\n\n1. `src/a.ts:3`: Off by one\nStops late.\n\n2. No test\nNone.",
  );
});

test("a finding is found again after its line moved", () => {
  const lines = ["a", "x = 1;", "b", "c", "  x  = 1;", "if (i <= n) {"];
  expect(currentLine(lines, { line: 4, code: "x = 1;" })).toBe(5);
  expect(currentLine(lines, { line: 1, code: "x = 1;" })).toBe(2);
  expect(currentLine(lines, { line: 1, code: "i <= n" })).toBe(6);
  expect(currentLine(lines, { line: 1, code: "y = 2;" })).toBeUndefined();
  expect(currentLine(lines, { line: 2 })).toBe(2);
  expect(currentLine(lines, { line: 9 })).toBeUndefined();
});

test("the next open finding can be further up", () => {
  const [first, second] = reported as [(typeof reported)[0], (typeof reported)[0]];
  expect(nextOpen(reported, keyOf(first))).toBe(second);
  expect(nextOpen(reported, keyOf(second))).toBe(first);
  expect(nextOpen([{ ...first, mark: "sent" }, second], keyOf(second))).toBeUndefined();
});
