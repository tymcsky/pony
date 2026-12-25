import { readFileSync } from "node:fs";

const KNOWN = ["--lines", "--unique", "--ignore-case", "--json"];
const args = process.argv.slice(2);
const options = args.filter((arg) => arg.startsWith("--"));
const unknown = options.find((option) => !KNOWN.includes(option));
if (unknown) {
  console.error(`There is no option ${unknown}.`);
  process.exit(2);
}
const has = (option) => options.includes(option);
let text = readFileSync(args.find((arg) => !arg.startsWith("--")), "utf8");
if (has("--ignore-case")) text = text.toLowerCase();
let parts = text.split(/\s+/).filter(Boolean);
if (has("--lines")) {
  parts = text.split(/\r?\n/);
  if (parts.at(-1) === "") parts.pop();
}
const count = has("--unique") ? new Set(parts).size : parts.length;
console.log(has("--json") ? JSON.stringify({ count }) : count);
