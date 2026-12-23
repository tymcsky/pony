// The words for when a scheduled task runs.
import type { Day, When } from "./api";

export const DAYS: [Day, string][] = [
  ["mon", "Mon"],
  ["tue", "Tue"],
  ["wed", "Wed"],
  ["thu", "Thu"],
  ["fri", "Fri"],
  ["sat", "Sat"],
  ["sun", "Sun"],
];
export const WEEKDAYS: Day[] = ["mon", "tue", "wed", "thu", "fri"];

export type Kind = "daily" | "weekdays" | "days" | "every" | "once";

export function kindOf(when: When): Kind {
  if (when.type !== "daily") return when.type;
  const days = when.days ?? [];
  if (days.length === 0 || days.length === 7) return "daily";
  return days.length === 5 && WEEKDAYS.every((day) => days.includes(day)) ? "weekdays" : "days";
}

export const UNITS = { minutes: 1, hours: 60, days: 1440 } as const;
export type Unit = keyof typeof UNITS;

/** The largest unit that has a whole number of them. */
export function split(minutes: number): [number, Unit] {
  const unit = (["days", "hours"] as const).find((unit) => minutes % UNITS[unit] === 0) ?? "minutes";
  return [minutes / UNITS[unit], unit];
}

export function describeWhen(when: When): string {
  if (when.type === "once") return `Once, on ${when.at.replace("T", " at ")}`;
  if (when.type === "every") {
    const [count, unit] = split(when.minutes);
    return count === 1 ? `Every ${unit.slice(0, -1)}` : `Every ${count} ${unit}`;
  }
  const kind = kindOf(when);
  if (kind === "daily") return `Every day at ${when.time}`;
  if (kind === "weekdays") return `On weekdays at ${when.time}`;
  const names = DAYS.filter(([day]) => when.days?.includes(day)).map(([, name]) => name);
  return `${names.join(", ")} at ${when.time}`;
}

const two = (value: number) => String(value).padStart(2, "0");
export const dayOf = (date: Date) => `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())}`;

/** A time as `today at 09:00`, or with the day if it is another one. */
export function moment(ms: number, now = Date.now()): string {
  const at = new Date(ms);
  const time = `${two(at.getHours())}:${two(at.getMinutes())}`;
  const near = [-1, 0, 1].find((days) => {
    const day = new Date(now);
    day.setDate(day.getDate() + days);
    return dayOf(day) === dayOf(at);
  });
  if (near !== undefined) return `${["yesterday", "today", "tomorrow"][near + 1]} at ${time}`;
  return `${DAYS[(at.getDay() + 6) % 7]![1]} ${dayOf(at)} at ${time}`;
}
