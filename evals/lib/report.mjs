// Sums up tries, and compares two sets of them.

const mean = (numbers) => numbers.reduce((sum, number) => sum + number, 0) / (numbers.length || 1);

/** Tries by the name of their task. */
const byTask = (tries) => Map.groupBy(tries, ({ task }) => task);

/** How much of a try was right. Results from before large tasks had parts do not say it. */
const shareOf = ({ passed, share }) => (passed ? 1 : (share ?? 0));

/** How much of the work was right, as the mean over the tasks, with its standard error. */
export function rate(tries) {
  const groups = [...byTask(tries).values()].map((group) => group.map(shareOf));
  const share = mean(groups.map(mean));
  // Only chance between tries of the same task counts here, and not how hard the tasks are.
  const variances = groups.map((group) => {
    const middle = mean(group);
    const spread = group.reduce((sum, value) => sum + (value - middle) ** 2, 0);
    return group.length > 1 ? spread / (group.length - 1) / group.length : NaN;
  });
  return { share, error: Math.sqrt(variances.reduce((sum, value) => sum + value, 0)) / (groups.length || 1) };
}

const percent = (value) => `${Math.round(value * 100)}%`;
const row = (cells) => `| ${cells.join(" | ")} |`;

export function report({ tries }) {
  const lines = [
    row(["Task", "Passed", "Right", "Seconds", "Tokens written", "Calls", "Failed calls"]),
    row(["---", "---", "---", "---", "---", "---", "---"]),
  ];
  const numbers = (group) =>
    ["seconds", "written", "calls", "failedCalls"].map((key) => Math.round(mean(group.map((one) => one[key]))));
  for (const [task, group] of byTask(tries)) {
    const passed = group.filter((one) => one.passed).length;
    lines.push(row([task, `${passed} of ${group.length}`, percent(rate(group).share), ...numbers(group)]));
  }
  const { share, error } = rate(tries);
  const chance = Number.isNaN(error) ? "" : ` ± ${Math.round(error * 100)}`;
  lines.push(row(["All", `${tries.filter((one) => one.passed).length} of ${tries.length}`, percent(share) + chance, ...numbers(tries)]));
  return lines.join("\n");
}

/** Compares the tasks that both sets have. */
export function compare(first, second) {
  const shared = new Set(second.tries.map(({ task }) => task));
  const names = new Set(first.tries.map(({ task }) => task).filter((task) => shared.has(task)));
  const [a, b] = [first, second].map(({ tries }) => tries.filter(({ task }) => names.has(task)));
  const lines = [
    row(["Task", first.label, second.label]),
    row(["---", "---", "---"]),
    ...[...names].map((task) => {
      const share = (tries) => percent(rate(tries.filter((one) => one.task === task)).share);
      return row([task, share(a), share(b)]);
    }),
  ];
  const [before, after] = [rate(a), rate(b)];
  lines.push(row(["All", percent(before.share), percent(after.share)]), "");
  const difference = after.share - before.share;
  const error = Math.hypot(before.error, after.error);
  const points = `${difference >= 0 ? "+" : ""}${Math.round(difference * 100)} points`;
  if (Number.isNaN(error)) {
    lines.push(`Difference: ${points}. With one try for a task, nobody can say if that is chance.`);
  } else if (Math.abs(difference) > 2 * error) {
    lines.push(`Difference: ${points}, more than chance explains (standard error ${Math.round(error * 100)}).`);
  } else {
    lines.push(`Difference: ${points}, which can be chance (standard error ${Math.round(error * 100)}).`);
  }
  return lines.join("\n");
}
