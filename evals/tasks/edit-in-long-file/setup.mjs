// Writes a long file in which many places look alike.
import { mkdirSync, writeFileSync } from "node:fs";

const letters = [..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"];
const codes = letters.flatMap((a) => letters.map((b) => a + b));
const rule = (code, index) =>
  `  {\n    country: "${code}",\n    rate: 0.${10 + (index % 13)},\n    reduced: ${index % 2 === 0},\n  },\n`;
mkdirSync("src", { recursive: true });
writeFileSync("src/rules.js", `export const rules = [\n${codes.map(rule).join("")}];\n`);
