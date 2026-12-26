// The agents that can do the tasks: how each one is started, and how to read what it reports.
import { spawn, spawnSync } from "node:child_process";

const events = (output) =>
  output.split("\n").flatMap((line) => {
    try {
      return [JSON.parse(line)];
    } catch {
      // Not every line is an event.
      return [];
    }
  });

/** What a try took. Tokens that come from the cache count as read. */
const empty = () => ({ read: 0, written: 0, calls: 0, failedCalls: 0, notices: [] });

export const AGENTS = {
  pony: {
    command: ({ program = "pony", model, effort }, prompt) => [
      program,
      "--print", prompt,
      "--mode", "auto",
      "--output", "stream-json",
      ...(model ? ["--model", model] : []),
      ...(effort ? ["--effort", effort] : []),
    ],
    read(output) {
      const found = empty();
      for (const { event } of events(output)) {
        if (event?.type === "turn_completed") {
          const { input, output, cache_read, cache_write } = event.usage;
          found.read += input + cache_read + cache_write;
          found.written += output;
        }
        if (event?.type === "notice") found.notices.push(event.message);
        if (event?.type === "item_completed" && event.item.kind === "tool_call") {
          found.calls++;
          if (event.item.status === "failed") found.failedCalls++;
        }
      }
      return found;
    },
  },
  opencode: {
    command: ({ program = "opencode", model }, prompt) => [
      program,
      "run", prompt,
      "--auto",
      "--format", "json",
      ...(model ? ["--model", model] : []),
    ],
    read(output) {
      const found = empty();
      for (const { type, part } of events(output)) {
        if (type === "step_finish" && part?.tokens) {
          const { input, output, reasoning = 0, cache } = part.tokens;
          found.read += input + (cache?.read ?? 0) + (cache?.write ?? 0);
          found.written += output + reasoning;
        }
        if (type === "tool_use") {
          found.calls++;
          if (part?.state?.status === "error") found.failedCalls++;
        }
      }
      return found;
    },
  },
};

/** Ends a program with everything that it started. */
function stop(child) {
  if (process.platform === "win32") {
    spawnSync("taskkill", ["/pid", String(child.pid), "/t", "/f"]);
    return;
  }
  try {
    process.kill(-child.pid, "SIGKILL");
  } catch {
    // It has just ended by itself.
  }
}

/** Lets an agent work in a folder, for some time at most. */
export function work([program, ...args], cwd, seconds) {
  return new Promise((resolve, reject) => {
    const start = performance.now();
    // On other systems than Windows, a group of its own can be ended as a whole.
    const child = spawn(program, args, {
      cwd,
      detached: process.platform !== "win32",
      stdio: ["ignore", "pipe", "pipe"],
    });
    let [output, errors, late] = ["", "", false];
    child.stdout.setEncoding("utf8").on("data", (text) => (output += text));
    child.stderr.setEncoding("utf8").on("data", (text) => (errors = (errors + text).slice(-2_000)));
    const timer = setTimeout(() => {
      late = true;
      stop(child);
    }, seconds * 1_000);
    child.on("error", (error) => {
      clearTimeout(timer);
      reject(new Error(`${program} could not be started: ${error.message}`));
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      resolve({ output, errors, late, code, seconds: (performance.now() - start) / 1_000 });
    });
  });
}
