import { overspent } from "./budget.js";
import { monthRange } from "./dates.js";
import { toCents, toText } from "./money.js";

const pad = (text, width) => text.padEnd(width);

/** The report for a month, as lines of text. */
export function report(ledger, month, budgets = {}) {
  const [from, to] = monthRange(month);
  const lines = [`Report for ${month}`];
  const width = Math.max(0, ...ledger.accounts().map((name) => name.length)) + 2;
  for (const account of ledger.accounts()) {
    lines.push(`${pad(account, width)}${toText(ledger.balance(account, to))}`);
  }
  const limits = Object.fromEntries(Object.entries(budgets).map(([name, text]) => [name, toCents(text)]));
  for (const { account, over } of overspent(ledger.between(from, to), limits)) {
    lines.push(`! ${account} is ${toText(over)} over its budget`);
  }
  return lines;
}
