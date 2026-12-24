// Collects the licenses of everything that ends up in Pony's downloads, because most of them ask that
// their text comes along.
//
//   node scripts/notices.mjs THIRD-PARTY.txt
//
// It needs Cargo, and `npm ci` in apps/ui before.
import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

const root = join(import.meta.dirname, "..");
const LICENSE_FILE = /^(licen[cs]e|copying|notice|unlicense|copyright)/i;

function run(program, args, folder) {
  // Node only starts npm with a shell on Windows. Nothing here comes from elsewhere.
  const shell = process.platform === "win32";
  return execFileSync(program, args, { cwd: join(root, folder), encoding: "utf8", maxBuffer: 1 << 28, shell });
}

function licenseTexts(folder) {
  return readdirSync(folder, { withFileTypes: true })
    .filter((entry) => entry.isFile() && LICENSE_FILE.test(entry.name))
    .map((entry) => readFileSync(join(folder, entry.name), "utf8").replaceAll("\r\n", "\n").trim());
}

/** The ids of all packages that end up in the program, so not those for tests and build scripts. */
export function shipped({ packages, resolve }) {
  const nodes = new Map(resolve.nodes.map((node) => [node.id, node]));
  const found = new Set();
  const open = packages.filter((pack) => !pack.source).map((pack) => pack.id);
  while (open.length > 0) {
    const id = open.pop();
    if (found.has(id)) continue;
    found.add(id);
    for (const { pkg, dep_kinds } of nodes.get(id)?.deps ?? []) {
      if (dep_kinds.some(({ kind }) => kind === null)) open.push(pkg);
    }
  }
  return found;
}

function crates(folder) {
  const metadata = JSON.parse(run("cargo", ["metadata", "--format-version", "1", "--locked"], folder));
  const ids = shipped(metadata);
  return metadata.packages
    .filter((pack) => pack.source && ids.has(pack.id))
    .map((pack) => ({
      name: `${pack.name} ${pack.version}`,
      license: pack.license ?? "see its text",
      source: pack.repository ?? `https://crates.io/crates/${pack.name}`,
      texts: licenseTexts(dirname(pack.manifest_path)),
    }));
}

function npmPackages(folder) {
  const [, ...paths] = run("npm", ["ls", "--omit=dev", "--all", "--parseable"], folder).trim().split(/\r?\n/);
  return paths.map((path) => {
    const pack = JSON.parse(readFileSync(join(path, "package.json"), "utf8"));
    return {
      name: `${pack.name} ${pack.version}`,
      license: pack.license ?? "see its text",
      source: `https://www.npmjs.com/package/${pack.name}`,
      texts: licenseTexts(path),
    };
  });
}

/** Lists all packages, and then each different text once with the packages that it belongs to. */
export function notices(packages) {
  const byName = new Map(packages.map((pack) => [pack.name, pack]));
  const sorted = [...byName.values()].sort((a, b) => (a.name < b.name ? -1 : 1));
  const byText = new Map();
  for (const { name, texts } of sorted) {
    for (const text of texts) byText.set(text, [...(byText.get(text) ?? []), name]);
  }
  const line = "=".repeat(80);
  return [
    "Pony contains the following software of others. Its source is at the address beside each name.",
    "The Android app also contains AndroidX, the Kotlin standard library, ZXing and",
    "zxing-android-embedded, all under the Apache License 2.0, whose text is below.",
    "",
    ...sorted.map(({ name, license, source }) => `${name} (${license}) ${source}`),
    ...[...byText].flatMap(([text, names]) => ["", line, `For ${names.join(", ")}:`, "", text]),
    "",
  ].join("\n");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [, , file] = process.argv;
  if (!file) throw new Error("Name the file to write, such as THIRD-PARTY.txt.");
  const rust = [".", "apps/desktop", "apps/android/native"].flatMap(crates);
  writeFileSync(file, notices([...rust, ...npmPackages("apps/ui")]));
}
