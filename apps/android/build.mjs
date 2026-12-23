// Builds the app: the interface, the native library, and the package around them.
//
//   node build.mjs                 for phones
//   node build.mjs --emulator      also for an emulator on a PC
//   node build.mjs --debug         one that can be looked into with Chrome
//
// It needs ANDROID_HOME with an NDK, and a JDK of version 17 or later. PONY_KEYSTORE and
// PONY_KEYSTORE_PASSWORD name the key that signs the app.
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { version } from "../ui/scripts/version.mjs";

const here = import.meta.dirname;
const windows = process.platform === "win32";
const has = (option) => process.argv.includes(option);
const MIN_SDK = 26;

function run(program, args, options = {}) {
  // Node only starts scripts with a shell on Windows. Nothing here comes from elsewhere.
  const shell = windows && /\.(cmd|bat)$/.test(program);
  execFileSync(program, args, { stdio: "inherit", shell, ...options });
}

const home = process.env.ANDROID_HOME;
if (!home) throw new Error("Set ANDROID_HOME to the folder of the Android SDK.");
const versions = existsSync(join(home, "ndk")) ? readdirSync(join(home, "ndk")) : [];
const newest = versions.sort((a, b) => parseInt(a) - parseInt(b)).at(-1);
if (!newest) throw new Error('The NDK is missing. Install it with: sdkmanager "ndk;28.2.13676358"');
const system = { win32: "windows-x86_64", darwin: "darwin-x86_64", linux: "linux-x86_64" }[process.platform];
const tools = join(home, "ndk", newest, "toolchains", "llvm", "prebuilt", system, "bin");

const ui = join(here, "..", "ui");
const npm = windows ? "npm.cmd" : "npm";
if (!existsSync(join(ui, "node_modules"))) run(npm, ["ci"], { cwd: ui });
run(npm, ["run", "build"], { cwd: ui });
const main = join(here, "app", "src", "main");
rmSync(join(main, "assets"), { recursive: true, force: true });
cpSync(join(ui, "dist"), join(main, "assets", "www"), { recursive: true });

rmSync(join(main, "jniLibs"), { recursive: true, force: true });
const targets = [["aarch64-linux-android", "arm64-v8a"], ...(has("--emulator") ? [["x86_64-linux-android", "x86_64"]] : [])];
for (const [target, abi] of targets) {
  const clang = join(tools, `${target}${MIN_SDK}-clang${windows ? ".cmd" : ""}`);
  const name = target.replaceAll("-", "_");
  const env = {
    ...process.env,
    [`CARGO_TARGET_${name.toUpperCase()}_LINKER`]: clang,
    [`CC_${name}`]: clang,
    [`AR_${name}`]: join(tools, `llvm-ar${windows ? ".exe" : ""}`),
  };
  const native = join(here, "native");
  run("rustup", ["target", "add", target], { cwd: native });
  run("cargo", ["build", "--release", "--locked", "--target", target], { cwd: native, env });
  mkdirSync(join(main, "jniLibs", abi), { recursive: true });
  cpSync(join(native, "target", target, "release", "libpony.so"), join(main, "jniLibs", abi, "libpony.so"));
}

const kind = has("--debug") ? "debug" : "release";
const gradle = join(here, windows ? "gradlew.bat" : "gradlew");
run(gradle, [kind === "debug" ? "assembleDebug" : "assembleRelease"], { cwd: here, env: { ...process.env, PONY_VERSION: version().number } });
console.log(`\n${join(here, "app", "build", "outputs", "apk", kind, `app-${kind}.apk`)}`);
