/** Compares what was spent with a budget for each account, in cents. */
export function overspent(entries, budgets) {
  const spent = new Map();
  for (const { account, cents } of entries) {
    if (cents < 0) spent.set(account, (spent.get(account) ?? 0) - cents);
  }
  return Object.entries(budgets)
    .filter(([account, budget]) => (spent.get(account) ?? 0) > budget)
    .map(([account, budget]) => ({ account, over: spent.get(account) - budget }));
}
