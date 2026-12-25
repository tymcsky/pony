const DAY = 86_400_000;

/** The day after, also across months. Dates are texts such as 2026-01-31. */
export const nextDay = (date) => new Date(Date.parse(date) + DAY).toISOString().slice(0, 10);

/** The first and the last day of a month such as 2026-02. */
export function monthRange(month) {
  const [year, number] = month.split("-").map(Number);
  const last = new Date(Date.UTC(year, number - 1, 0)).getUTCDate();
  return [`${month}-01`, `${month}-${String(last).padStart(2, "0")}`];
}
