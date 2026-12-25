import { existsSync, readFileSync } from "node:fs";
import { parse } from "./src/csv.js";
import { Ledger } from "./src/ledger.js";
import { report } from "./src/report.js";

const [month, ...files] = process.argv.slice(2);
const ledger = new Ledger();
for (const file of files) ledger.add(parse(readFileSync(file, "utf8")));
const budgets = existsSync("budgets.json") ? JSON.parse(readFileSync("budgets.json", "utf8")) : {};
console.log(report(ledger, month, budgets).join("\n"));
