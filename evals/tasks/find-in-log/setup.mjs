// Writes a log of 24,000 lines, in which one request never returns its connection.
import { writeFileSync } from "node:fs";

const LEAK = 3127;
const lines = [];
let time = Date.UTC(2026, 0, 5, 1);
const log = (level, text) => {
  time += 37;
  lines.push(`${new Date(time).toISOString()} ${level} ${text}`);
};
const id = (number) => `req-${((number * 7919) % 99991).toString(36).padStart(4, "0")}`;
for (let request = 0; lines.length < 24_000; request++) {
  log("INFO", `${id(request)} GET /orders/${(request * 31) % 1000}`);
  log("DEBUG", `${id(request)} pool: connection taken`);
  if (request % 50 === 7) log("WARN", `${id(request)} slow query, 812 ms`);
  if (request % 90 === 11) log("ERROR", `${id(request)} order not found`);
  const leaks = request >= LEAK && (request - LEAK) % 40 === 0;
  if (!leaks) log("DEBUG", `${id(request)} pool: connection returned`);
  log("INFO", `${id(request)} done`);
}
log("ERROR", "pool: no connection left");
writeFileSync("server.log", `${lines.join("\n")}\n`);
