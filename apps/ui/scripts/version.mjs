// The version of a build: the number of commits so far, and the last one of them, as
// `crates/pony-cli/build.rs` works it out.
//
//   node scripts/version.mjs                     0.1.312 (6a67546, 2026-12-22)
//   node scripts/version.mjs --number            0.1.312
//   node scripts/version.mjs --tauri file.json   writes settings for `tauri build --config`
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const root = join(import.meta.dirname, "..", "..", "..");

export function version() {
  const [, whole = "0.0.0", start = "0.0"] = /^version = "((\d+\.\d+)\.\d+)"/m.exec(readFileSync(join(root, "Cargo.toml"), "utf8")) ?? [];
  const git = (...args) => execFileSync("git", args, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
  try {
    // The source could also be a copy inside of another repository.
    if (!existsSync(join(git("rev-parse", "--show-toplevel"), "crates", "pony-cli", "build.rs"))) throw new Error("not Pony");
    const commit = git("log", "-1", "--format=%h, %cs");
    // A shallow copy of the repository does not know how many there are.
    const count = git("rev-parse", "--is-shallow-repository") === "false" ? git("rev-list", "--count", "HEAD") : "0";
    return { number: `${start}.${count}`, full: `${start}.${count} (${commit})` };
  } catch {
    return { number: whole, full: whole };
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { number, full } = version();
  const [, , option, file] = process.argv;
  if (option === "--tauri") writeFileSync(file, JSON.stringify({ version: number }));
  else console.log(option === "--number" ? number : full);
}
