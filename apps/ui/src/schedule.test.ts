import { expect, test } from "vitest";
import type { When } from "./api";
import { describeWhen, kindOf, moment, split } from "./schedule";

test("times are said as a person would", () => {
  const daily = (days: string[]) => ({ type: "daily", time: "09:00", days }) as When;
  expect(describeWhen(daily([]))).toBe("Every day at 09:00");
  expect(describeWhen(daily(["fri", "mon", "tue", "wed", "thu"]))).toBe("On weekdays at 09:00");
  expect(describeWhen(daily(["thu", "mon"]))).toBe("Mon, Thu at 09:00");
  expect(kindOf(daily(["mon", "tue", "wed", "thu", "sat"]))).toBe("days");
  expect(describeWhen({ type: "every", minutes: 60 })).toBe("Every hour");
  expect(describeWhen({ type: "every", minutes: 90 })).toBe("Every 90 minutes");
  expect(describeWhen({ type: "once", at: "2026-12-24T09:00" })).toBe("Once, on 2026-12-24 at 09:00");
  expect(split(2880)).toEqual([2, "days"]);
});

test("a day that is near has a name", () => {
  const at = (day: number, hour: number) => new Date(2026, 11, day, hour, 5).getTime();
  expect(moment(at(24, 9), at(23, 23))).toBe("tomorrow at 09:05");
  expect(moment(at(22, 9), at(23, 1))).toBe("yesterday at 09:05");
  expect(moment(at(28, 9), at(23, 1))).toBe("Mon 2026-12-28 at 09:05");
});
