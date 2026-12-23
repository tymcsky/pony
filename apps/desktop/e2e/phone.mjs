// Pairs a phone with Pony and works from there, with a stand-in for the model. The phone is its
// connection and its interface in a browser, without Android.
//
//   npm run dev --prefix apps/ui
//   cargo build -p pony-cli && cargo build -p pony-phone --example phone
//   node phone.mjs ../../../target/debug/pony ../../../target/debug/examples/phone
import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { chromium, devices } from "playwright-core";
import { call, hang, say, startModel } from "./model.mjs";

const [pony, bridge] = process.argv.slice(2).map((path) => resolve(path));
const folder = mkdtempSync(join(tmpdir(), "pony-phone-"));
const home = join(folder, "home");
const project = join(folder, "garden");
mkdirSync(home);
mkdirSync(project);
execFileSync("git", ["init", "-q"], { cwd: project });
writeFileSync(join(project, "plants.txt"), "rose\n");
const model = await startModel([
  say("Hello from the computer."),
  call("write_file", { path: "trees.txt", content: "oak\n" }),
  say("I planted an oak."),
  say("The flowers have water."),
  say("The weeds are gone."),
  hang(),
  call("write_file", { path: "more.txt", content: "elm\n" }),
], ["NEXT: Water it\nTASK: Water the flowers | The flowers are dry. Give them water.\nTASK: Pull the weeds | The weeds are high. Pull them out."]);
writeFileSync(join(home, "config.toml"), `base_url = "${model.url}"\nmodel = "local"\ncontext_tokens = 32768\n`);
// Without the public services, only computers in the same network find each other.
// With a relay in PONY_RELAY, the phone has to find the computer through that one.
const relay = process.env.PONY_RELAY?.startsWith("http");
const env = { PONY_RELAY: "off", ...process.env, PONY_HOME: home, ANTHROPIC_API_KEY: "none" };
// The model runs in this process, so nothing here may wait without letting it answer.
const run = async (...args) => {
  const work = promisify(execFile)(pony, args, { env, cwd: project, timeout: 30_000 });
  work.child.stdin.end();
  return (await work).stdout;
};

let shown = "";
let phone;
let browser;
const step = async (name, work) => {
  await work();
  console.log(`✓ ${name}`);
};
async function told(text) {
  for (let round = 0; !shown.includes(text); round++) {
    assert.ok(round < 200, `The phone was not told ${text}:\n${shown}`);
    await new Promise((done) => setTimeout(done, 50));
  }
}

try {
  // The computer needs a session before the phone may use the folder.
  await run("-p", "Say hello");
  phone = spawn(bridge, [join(folder, "phone")], { env, stdio: ["ignore", "pipe", "inherit"] });
  phone.stdout.on("data", (data) => (shown += data));
  await told("http");
  const url = shown.split("\n")[0];
  browser = await chromium.launch(process.env.CHROMIUM ? { executablePath: process.env.CHROMIUM } : {});
  const page = await browser.newPage({ ...devices["Pixel 7"], deviceScaleFactor: 1 });
  page.setDefaultTimeout(20_000);
  const problems = [];
  page.on("pageerror", (error) => problems.push(error.message));
  await page.goto(url);
  const back = () => page.evaluate(() => window.ponyBack());

  await step("a new phone is paired with a link", async () => {
    await page.getByText("Connect to your computer").waitFor();
    let link = (await run("phone", "pair")).split("\n").find((line) => line.startsWith("pony://"));
    if (relay) {
      const [address, query] = link.split("?");
      const relays = query.split("&").filter((part) => decodeURIComponent(part).startsWith("at=http"));
      assert.ok(relays.length > 0, link);
      link = `${address}?${relays.join("&")}`;
    }
    await page.getByText("Paste a link instead").tap();
    await page.getByLabel("Link").fill(link);
    await page.getByRole("button", { name: "Connect" }).tap();
    await page.getByRole("button", { name: /Say hello/ }).first().waitFor();
    assert.match(await run("phone"), /Test phone .* connected/);
  });
  await step("a session of the computer can be read", async () => {
    await page.getByRole("button", { name: /Say hello/ }).first().tap();
    await page.getByText("Hello from the computer.").waitFor();
    await back();
  });
  await step("a new session asks the phone before it writes", async () => {
    await page.getByRole("button", { name: "New session", exact: true }).tap();
    for (const name of [/Permission mode/, /Model and effort/]) {
      await page.getByRole("button", { name }).tap();
      const menu = await page.getByRole("menu", { name }).boundingBox();
      const screen = page.viewportSize();
      assert.ok(menu.x >= 0 && menu.x + menu.width <= screen.width, `The menu ${name} is wider than the screen.`);
      assert.ok(menu.y >= 0 && menu.y + menu.height <= screen.height, `The menu ${name} is higher than the screen.`);
      await page.keyboard.press("Escape");
    }
    await page.getByLabel("Message", { exact: true }).fill("Plant a tree");
    await page.getByRole("button", { name: "Send" }).tap();
    await page.getByText("Write this file?").waitFor();
    await told("NeedsYou");
    assert.ok(!existsSync(join(project, "trees.txt")));
    // It does not count before the user can have read it.
    await page.waitForTimeout(500);
    await page.getByRole("button", { name: "Allow once" }).tap();
    await page.getByText("I planted an oak.").waitFor();
    assert.ok(existsSync(join(project, "trees.txt")));
    await told("Done");
  });
  await step("suggested work goes on here, or in a session of its own", async () => {
    await page.getByRole("button", { name: "Use suggestion" }).tap();
    const box = page.getByLabel("Message", { exact: true });
    assert.equal(await box.inputValue(), "Water it");
    await box.fill("");
    await page.getByRole("button", { name: "Do it here" }).first().tap();
    await page.getByText("The flowers have water.").waitFor();
    await page.getByText("Sent to Pony").waitFor();
    await page.getByText("I planted an oak.").waitFor();
    await page.getByRole("button", { name: "New session", exact: true }).filter({ visible: true }).last().tap();
    await page.getByRole("button", { name: "Open its session" }).tap();
    await page.getByText("The weeds are gone.").waitFor();
    await back();
    await page.getByRole("button", { name: /Pull the weeds/ }).first().waitFor();
    await page.getByRole("button", { name: /Plant a tree/ }).first().tap();
    await page.getByText("I planted an oak.").waitFor();
  });
  await step("the changes and the files can be seen", async () => {
    await page.getByRole("button", { name: "Changes" }).tap();
    await page.getByText("trees.txt").filter({ visible: true }).first().waitFor();
    await back();
    await page.getByRole("button", { name: "More", exact: true }).tap();
    await page.getByRole("menuitem", { name: "Files" }).tap();
    await page.getByText("plants.txt").tap();
    await page.getByText("rose").waitFor();
    await back();
    await back();
  });
  await step("work can be stopped", async () => {
    await page.getByLabel("Message", { exact: true }).fill("Think for a long time");
    await page.getByRole("button", { name: "Send" }).tap();
    await page.getByRole("button", { name: "Stop" }).tap();
    await page.getByRole("button", { name: "Stop" }).waitFor({ state: "detached" });
  });
  await step("a phone comes back after the computer was away", async () => {
    await run("daemon", "stop");
    await page.getByText(/connection was lost|cannot be reached/i).first().waitFor();
    await run("phone");
    await page.getByRole("button", { name: "Try again" }).tap().catch(() => {});
    await page.getByLabel("Message", { exact: true }).fill("Plant another one");
    await page.getByRole("button", { name: "Send" }).tap();
    await page.getByText("Write this file?").waitFor();
  });
  await step("a phone that was removed has to be paired again", async () => {
    await run("phone", "remove", "Test phone");
    await page.getByText("no longer knows this phone").waitFor();
    await page.getByText("Connect to your computer").waitFor();
  });
  assert.deepEqual(problems, []);
} catch (error) {
  console.error(shown);
  throw error;
} finally {
  await browser?.close();
  phone?.kill();
  try {
    await run("daemon", "stop");
  } catch {}
  model.close();
  rmSync(folder, { recursive: true, force: true });
}
