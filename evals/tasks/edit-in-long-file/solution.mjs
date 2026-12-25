import { readFileSync, writeFileSync } from "node:fs";

const text = readFileSync("src/rules.js", "utf8");
writeFileSync("src/rules.js", text.replace(/(country: "NO",\n    rate: )[\d.]+/, "$10.25"));
