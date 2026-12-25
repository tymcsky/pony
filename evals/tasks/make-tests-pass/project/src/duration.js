const UNITS = { s: 1, m: 60, h: 360 };

/** Reads a duration such as "1h30m" and returns its seconds. */
export function seconds(text) {
  let total = 0;
  for (const [, count, unit] of text.matchAll(/(\d)([smh])/g)) {
    total += Number(count) * UNITS[unit];
  }
  return total;
}

/** Writes seconds as short as possible, such as "1h30m". */
export function duration(total) {
  const parts = [];
  for (const unit of ["h", "m", "s"]) {
    const count = Math.round(total / UNITS[unit]);
    if (count) parts.push(count + unit);
    total -= count * UNITS[unit];
  }
  return parts.join("");
}
