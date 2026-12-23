// Does a whole task in the real app, with a stand-in for the model.
//
//   node run.mjs path/to/pony-desktop.exe      Windows, where the window can be controlled
//   node run.mjs --bridge path/to/bridge path/to/pony      a browser, while `npm run dev` runs in apps/ui
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright-core";
import { call, hang, say, startModel } from "./model.mjs";

const args = process.argv.slice(2);
const bridge = args[0] === "--bridge";
const shots = process.env.SHOTS ?? join(tmpdir(), "pony-shots");
mkdirSync(shots, { recursive: true });

const folder = realpathSync.native(mkdtempSync(join(tmpdir(), "pony-e2e-")));
const home = join(folder, "home");
const project = join(folder, "sums");
mkdirSync(home);
mkdirSync(project);
writeFileSync(join(project, "sums.txt"), "1 + 1 = 3\n2 + 2 = 4\n");
const git = (...rest) => execFileSync("git", rest, { cwd: project });
git("init", "--quiet", "--initial-branch=main");
git("add", ".");
git("-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "--quiet", "-m", "Start");

// The page of the project's "dev server".
const site = createServer((_, response) => {
  response.writeHead(200, { "content-type": "text/html" }).end("<h1>Sums that add up</h1>");
});
await new Promise((resolve) => site.listen(0, "127.0.0.1", resolve));
const address = `http://localhost:${site.address().port}`;

const model = await startModel([
  call("read_file", { path: "sums.txt" }),
  call("edit_file", { path: "sums.txt", old_text: "1 + 1 = 3", new_text: "1 + 1 = 2" }),
  call("shell", { command: `echo "The page is on ${address}/"` }),
  say("The first sum was wrong. It is **2** now."),
  call("ask_user", { question: "Which sums are next?", choices: [{ label: "Harder ones", explanation: "With three numbers." }, { label: "None" }] }),
  say("I changed it as you asked."),
  call("agent", { name: "checker", task: "Check the sums." }),
  say("All sums are right."),
  say("The agent agrees."),
  say("Yes, I counted twice."),
  [
    ...call("update_tasks", { tasks: [{ title: "Look for more sums", status: "in_progress", agent: "looker" }, { title: "Add them up", status: "pending" }] }),
    ...call("agent", { name: "looker", task: "Look for more sums." }),
  ],
  hang(),
  say("Then I go on without it. All sums are in `sums.txt:2`."),
  // Pony reminds the model of the steps that are still open.
  say("The rest is not needed."),
  call("shell", { command: "echo listening; sleep 300", background: true }),
  say("The server runs."),
  say("The steps can wait."),
  say("Your notes like seven."),
  // The session with its own copy of the project.
  call("write_file", { path: "more.txt", content: "4 + 4 = 8\n" }),
  say("There is one more now."),
  // The side chat, and then auto mode, which only checks a command that the sandbox does not contain.
  say("Because you wanted **more**."),
  call("shell", { command: "sort sums.txt > sorted.txt", outside_sandbox: true }),
  say("ALLOW"),
  call("shell", { command: "echo sums > ../elsewhere.txt", outside_sandbox: true }),
  say("ASK: writes a file outside the project"),
  say("The sums are sorted."),
  // The scheduled task.
  say("Nothing is wrong today."),
  // The review. Pony asks for the list, because the model forgets it at first.
  say("The first sum is wrong."),
  call("report_findings", {
    findings: [
      { title: "There is no third sum", detail: "Two are few.", severity: "low", path: "sums.txt" },
      { title: "The first sum is wrong", detail: "It is **2**.", severity: "high", path: "sums.txt", line: 2, code: "1 + 1 = 3" },
    ],
  }),
  say("I looked at everything."),
  say("I corrected the sum."),
  // The project.
  call("save_artifact", { name: "sum-plan.md", content: "# Sums\n\nAdd **carefully**.\n" }),
  say("The plan is saved."),
  say("I know the plan."),
  say("Hello again."),
], ["NEXT: Add a harder sum\nTASK: Name the file better | Rename sums.txt to addition.txt."]);
writeFileSync(join(home, "config.toml"), `base_url = "${model.url}"\nmodel = "local"\ncontext_tokens = 32768\n`);

const env = { ...process.env, PONY_HOME: home };
let app;
let browser;
let page;

async function open() {
  if (bridge) {
    app = spawn(args[1], [args[2]], { env, stdio: ["ignore", "pipe", "inherit"] });
    const url = await new Promise((resolve) => app.stdout.once("data", (data) => resolve(String(data).trim())));
    browser = await chromium.launch(process.env.CHROMIUM ? { executablePath: process.env.CHROMIUM } : {});
    page = await browser.newPage({ viewport: { width: Number(process.env.WIDTH ?? 1360), height: 860 } });
    await page.goto(url);
    return;
  }
  const data = join(folder, "webview");
  // The browser writes the port that it chose into this file.
  const chosen = join(data, "EBWebView", "DevToolsActivePort");
  rmSync(chosen, { force: true });
  app = spawn(args[0], [], {
    env: { ...env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=0", WEBVIEW2_USER_DATA_FOLDER: data },
    stdio: "inherit",
  });
  let problem;
  for (let round = 0; round < 60; round++) {
    await new Promise((resolve) => setTimeout(resolve, 1000));
    if (app.exitCode !== null) throw new Error(`The app ended with exit code ${app.exitCode}.`);
    try {
      const port = readFileSync(chosen, "utf8").split("\n")[0].trim();
      browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
      page = browser.contexts()[0].pages()[0];
      if (page) return;
      problem = new Error("The browser has no page.");
      await browser.close();
    } catch (error) {
      problem = error;
    }
  }
  throw problem;
}

async function close() {
  await browser?.close().catch(() => {});
  app?.kill();
  await new Promise((resolve) => (app && app.exitCode === null && !app.signalCode ? app.once("exit", resolve) : resolve()));
}

const errors = [];
let current = "start";
const failed = (text) => {
  // On Windows, Tauri's own script also runs in the frame of the preview, where it finds nothing.
  const known = current.includes("preview") && text.endsWith("Cannot read properties of undefined (reading 'plugins')");
  if (!known) errors.push(`${current}: ${text}`);
};
const shot = async (name) => page.screenshot({ path: join(shots, `${name}.png`) });
const step = async (name, work) => {
  const start = Date.now();
  current = name;
  await work();
  console.log(`ok  ${name} (${Date.now() - start} ms)`);
};

try {
  await open();
  page.setDefaultTimeout(Number(process.env.STEP_TIMEOUT ?? 30_000));
  page.on("pageerror", (error) => failed(String(error)));
  page.on("console", (message) => message.type() === "error" && failed(message.text()));

  await step("the app starts and shows the page for a new session", async () => {
    // The dialog for folders belongs to the system, so the folder is set as if it was chosen before.
    await page.addInitScript((folder) => {
      if (window !== top || localStorage.getItem("pony.preferences")?.includes("sums")) return;
      localStorage.setItem("pony.preferences", JSON.stringify({ folder }));
    }, project);
    await page.reload();
    await page.getByText("What's next in sums?").waitFor();
    await page.getByRole("button", { name: /Model and effort/ }).getByText("local").waitFor();
    await shot("1-new");
  });
  await step("a message starts a session, which asks before it changes a file", async () => {
    await page.getByLabel("Message").fill("Fix the sums");
    await page.keyboard.press("Enter");
    await page.getByText("Make this change?").waitFor();
    await shot("2-question");
    assert.match(readFileSync(join(project, "sums.txt"), "utf8"), /= 3/);
    await page.getByRole("button", { name: "Allow once" }).click();
  });
  await step("the command runs after it was allowed", async () => {
    // The command only reads in some shells, and does not need an answer there.
    const question = page.getByText("Run this command?");
    const answer = page.getByText("The first sum was wrong.");
    // On Windows, the first command in a new home also sets up the sandbox, which can take a while.
    const timeout = 120_000;
    await question.or(answer).first().waitFor({ timeout });
    if (await question.isVisible()) await page.getByRole("button", { name: "Allow once" }).click();
    await answer.waitFor({ timeout });
    assert.match(readFileSync(join(project, "sums.txt"), "utf8"), /1 \+ 1 = 2/);
  });
  await step("Pony suggests the next message and other work", async () => {
    await page.getByText("Rename sums.txt to addition.txt.").waitFor();
    await shot("2-suggestions");
    const box = page.getByLabel("Message", { exact: true });
    assert.equal(await box.getAttribute("placeholder"), "Add a harder sum");
    await box.press("Tab");
    assert.equal(await box.inputValue(), "Add a harder sum");
    await box.fill("");
  });
  await step("the changes can be reviewed", async () => {
    await page.keyboard.press("Control+Shift+D");
    const line = page.locator(".panel tr.added", { hasText: "1 + 1 = 2" });
    await line.waitFor();
    await line.hover();
    await line.getByRole("button").click();
    await page.getByLabel("Comment", { exact: true }).fill("Say why.");
    await page.keyboard.press("Enter");
    await shot("3-review");
    await page.getByRole("button", { name: "Send to Pony" }).click();
    await page.getByRole("button", { name: "Harder ones With three numbers." }).waitFor();
    await shot("3-choices");
    await page.getByRole("button", { name: "Harder ones" }).click();
    await page.getByText("I changed it as you asked.").waitFor();
    assert.match(JSON.stringify(model.requests.at(-1).messages.at(-1)), /Harder ones/);
    assert.match(JSON.stringify(model.requests.at(-1).messages), /sums\.txt, line 1.*Say why\./);
  });
  await step("the terminal runs a command", async () => {
    await page.keyboard.press("Control+Backquote");
    const rows = page.locator(".terminal .xterm-rows");
    await rows.waitFor();
    await page.locator(".terminal textarea").focus();
    // The shell has to be ready.
    await page.waitForFunction(() => document.querySelector(".xterm-rows")?.textContent.trim());
    await page.keyboard.type("git status --short > seen.txt; echo do''ne");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => /(^|[^'])done/.test(document.querySelector(".xterm-rows")?.textContent ?? ""));
    assert.match(readFileSync(join(project, "seen.txt")).toString().replaceAll("\0", ""), /M sums\.txt/);
    await shot("4-terminal");
  });
  await step("the preview shows the page that the output named", async () => {
    await page.keyboard.press("Control+Shift+KeyB");
    await page.getByRole("button", { name: `Open ${address}` }).click();
    await page.frameLocator("iframe").getByText("Sums that add up").waitFor();
    await shot("5-preview");
  });
  await step("a file can be edited", async () => {
    await page.keyboard.press("Control+Shift+KeyF");
    await page.getByRole("button", { name: "sums.txt", exact: true }).click();
    await page.getByRole("button", { name: "Edit", exact: true }).click();
    const text = page.getByLabel("Text of sums.txt");
    await text.fill("1 + 1 = 2\n2 + 2 = 4\n3 + 3 = 6\n");
    await page.keyboard.press("Control+KeyS");
    await text.waitFor({ state: "detached" });
    assert.match(readFileSync(join(project, "sums.txt"), "utf8"), /3 \+ 3 = 6/);
    await shot("6-file");
  });
  await step("the user can talk to an agent", async () => {
    await page.keyboard.press("Control+Backslash");
    await page.getByLabel("Message", { exact: true }).fill("Let an agent check them");
    await page.keyboard.press("Enter");
    await page.getByText("The agent agrees.").waitFor();
    // The list beside the chat is hidden in a narrow window, but this button is always there.
    await page.getByRole("button", { name: "Tasks and agents" }).click();
    await page.locator(".activity").getByRole("button", { name: /^checker/ }).click();
    await page.getByText("All sums are right.").waitFor();
    await page.getByLabel("Message to checker").fill("Are you sure?");
    await page.keyboard.press("Enter");
    await page.getByText("Yes, I counted twice.").waitFor();
    await shot("7-agent");
    await page.keyboard.press("Escape");
    await page.getByText("The agent agrees.").waitFor();
  });
  await step("the user sees which agent has a task, and can stop it", async () => {
    // The talk with the agent did not set the session to work.
    assert.match(JSON.stringify(model.requests.at(-1).messages.at(-1)), /Are you sure/);
    await page.getByLabel("Message", { exact: true }).fill("Look for more");
    await page.keyboard.press("Enter");
    await page.getByText("1 agent at work").waitFor();
    await page.getByLabel("Message", { exact: true }).fill("/tasks");
    await page.keyboard.press("Escape");
    await page.keyboard.press("Enter");
    const list = page.locator(".activity");
    await list.locator(".in_progress", { hasText: "Look for more sums" }).getByRole("button", { name: "looker" }).waitFor();
    await shot("8-tasks");
    // Its question to the model has to be the one that gets no answer.
    while (!JSON.stringify(model.requests.at(-1).messages[0]).includes("Look for more sums")) await page.waitForTimeout(50);
    await list.getByRole("button", { name: "Stop looker" }).click();
    await page.getByText("Then I go on without it.").waitFor();
    assert.match(JSON.stringify(model.requests.at(-1).messages), /The person stopped this agent/);
    await page.getByText("The rest is not needed.").waitFor();
    assert.equal(await page.locator(".session-agents, .running-bar").count(), 0);
  });
  await step("a right click offers what fits, and a named file opens at its line", async () => {
    const file = page.locator(".markdown a", { hasText: "sums.txt:2" });
    await file.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Add to the message" }).click();
    assert.equal(await page.getByLabel("Message", { exact: true }).inputValue(), "sums.txt ");
    await page.getByLabel("Message", { exact: true }).click({ button: "right" });
    await page.getByRole("menuitem", { name: "Paste" }).waitFor();
    await shot("9-menu");
    await page.keyboard.press("Escape");
    await page.getByLabel("Message", { exact: true }).fill("");
    await page.keyboard.press("ArrowUp");
    assert.equal(await page.getByLabel("Message", { exact: true }).inputValue(), "Look for more");
    await page.getByLabel("Message", { exact: true }).fill("");
    await file.click();
    await page.locator(".at-line", { hasText: "2 + 2 = 4" }).waitFor();
    await page.keyboard.press("Control+Backslash");
  });
  await step("a command in the background shows what it prints", async () => {
    await page.getByLabel("Message", { exact: true }).fill("Start the server");
    await page.keyboard.press("Enter");
    const question = page.getByText("Run this command?");
    const answer = page.getByText("The server runs.");
    await question.or(answer).first().waitFor();
    if (await question.isVisible()) await page.getByRole("button", { name: "Allow once" }).click();
    await answer.waitFor();
    await page.getByText("The steps can wait.").waitFor();
    await page.getByRole("button", { name: "1 command in the background" }).click();
    await page.locator(".activity").getByRole("button", { name: /Show what it prints|echo listening/ }).first().click();
    await page.locator(".command-output", { hasText: "listening" }).waitFor();
    await shot("9-output");
    await page.locator(".activity").getByRole("button", { name: /^Stop / }).click();
    await page.locator(".activity").getByText("stopped", { exact: true }).waitFor();
    await page.keyboard.press("Control+Backslash");
  });
  await step("any file can be attached, and the context shows it", async () => {
    await page.locator("input[type=file]").setInputFiles([
      { name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("Seven is a nice sum.\n") },
      { name: "data.bin", mimeType: "", buffer: Buffer.from([0, 1, 2, 255]) },
    ]);
    await page.getByRole("button", { name: "Remove data.bin" }).waitFor();
    await shot("9-attached");
    await page.getByLabel("Message", { exact: true }).fill("Read my notes");
    await page.keyboard.press("Enter");
    await page.getByText("Your notes like seven.").waitFor();
    await page.getByText("notes.txt, data.bin").waitFor();
    const sent = JSON.stringify(model.requests.at(-1).messages);
    assert.match(sent, /attachments\/\w{8}\/notes\.txt.*Seven is a nice sum/);
    assert.match(sent, /data\.bin.*4 bytes/);
    assert.doesNotMatch(git("status", "--short").toString(), /\.pony/);
    await page.getByRole("button", { name: /tokens of context used/ }).click();
    const parts = page.getByRole("dialog", { name: "What fills the context" });
    await parts.getByText("Attached files").waitFor();
    await parts.getByText("Free", { exact: true }).waitFor();
    await shot("9-context");
    await page.keyboard.press("Escape");
    await parts.waitFor({ state: "detached" });
  });
  await step("a session in its own copy changes the project only when the user wants it", async () => {
    await page.keyboard.press("Control+KeyN");
    await page.getByRole("button", { name: "Own copy" }).click();
    await shot("9-own-copy");
    await page.getByLabel("Message", { exact: true }).fill("Write more");
    await page.keyboard.press("Enter");
    await page.getByRole("button", { name: "Allow once" }).click();
    await page.getByText("There is one more now.").waitFor();
    assert.ok(!existsSync(join(project, "more.txt")));
    await page.keyboard.press("Control+Shift+D");
    await page.locator(".panel tr.added", { hasText: "4 + 4 = 8" }).waitFor();
    await shot("9-copy");
    await page.locator(".panel").getByRole("button", { name: "Bring into the project" }).click();
    await page.getByText("Brought the changes into the project").waitFor();
    assert.equal(readFileSync(join(project, "more.txt"), "utf8").trim(), "4 + 4 = 8");
  });
  await step("a question on the side does not reach the session", async () => {
    await page.keyboard.press("Control+Semicolon");
    await page.getByLabel("Question on the side").fill("Why this file?");
    await page.keyboard.press("Enter");
    await page.locator(".aside-chat strong", { hasText: "more" }).waitFor();
    await shot("9-aside");
    await page.keyboard.press("Escape");
  });
  await step("auto mode only asks about unusual calls", async () => {
    await page.getByRole("button", { name: /Permission mode/ }).click();
    await page.getByRole("menuitemradio", { name: /^Auto/ }).click();
    await page.locator(".mode-auto").waitFor();
    await page.getByLabel("Message", { exact: true }).fill("Sort them");
    await page.keyboard.press("Enter");
    await page.getByText("Writes a file outside the project").waitFor();
    await shot("9-auto");
    await page.getByRole("button", { name: "Decline", exact: true }).click();
    await page.getByLabel("What Pony should do instead").press("Enter");
    await page.getByText("The sums are sorted.").waitFor();
    assert.doesNotMatch(JSON.stringify(model.requests.at(-1).messages), /Why this file/);
    await page.keyboard.press("Control+Shift+Tab");
    await page.getByText("The rest is not needed.").waitFor();
  });
  const config = () => readFileSync(join(home, "config.toml"), "utf8");
  const saved = async (text) => {
    for (let round = 0; !config().includes(text); round++) {
      assert.ok(round < 100, `${text} is not in the settings:\n${config()}`);
      await page.waitForTimeout(50);
    }
  };
  const pageOf = (name) => page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name }).click();
  await step("a setting goes into the file, and the file into the settings", async () => {
    await page.keyboard.press("Control+Comma");
    await page.locator("output", { hasText: /^0\.\d+\.\d+/ }).waitFor();
    await pageOf("Agents");
    await page.getByLabel("How many work at the same time").fill("2");
    await page.keyboard.press("Enter");
    await saved("[agents]\nmax_running = 2");
    await shot("10-agents");
    await pageOf("Settings file");
    const text = page.getByLabel("Settings file", { exact: true });
    await text.fill((await text.inputValue()).replace("max_running = 2", "max_running = 3"));
    await page.keyboard.press("Control+KeyS");
    await saved("max_running = 3");
    await pageOf("Agents");
    assert.equal(await page.getByLabel("How many work at the same time").inputValue(), "3");
  });
  await step("models on this computer are added, and take turns", async () => {
    await pageOf("Models");
    const free = createServer();
    await new Promise((resolve) => free.listen(0, "127.0.0.1", resolve));
    const { port } = free.address();
    await new Promise((resolve) => free.close(resolve));
    const server = join(import.meta.dirname, "local.mjs");
    const add = async (way) => {
      await page.getByRole("button", { name: "Add a model" }).click();
      await page.getByRole("button", { name: way }).click();
    };
    await page.getByRole("button", { name: "Add a model" }).click();
    await page.getByText("What do you want to use?").waitFor();
    await shot("11-add-model");
    await page.getByRole("button", { name: "An online service" }).click();
    await shot("11-online");
    await page.getByLabel("Service", { exact: true }).selectOption("other");
    await page.getByLabel("Address", { exact: true }).fill(`${model.url}/v1`);
    await page.getByRole("button", { name: "Show the models" }).click();
    await page.getByLabel("Model", { exact: true }).fill("maker/far-away");
    await page.getByRole("button", { name: "maker/far-away" }).click();
    assert.equal(await page.getByLabel("Name", { exact: true }).inputValue(), "far-away");
    await page.getByRole("button", { name: "Add the model" }).click();
    await saved('model = "maker/far-away"');
    await add("A server that already runs");
    await page.getByRole("button", { name: "Look again" }).and(page.locator(":enabled")).waitFor();
    await shot("11-running");
    await page.getByRole("button", { name: "Back" }).click();
    await page.getByRole("button", { name: "A model that Pony starts" }).click();
    await shot("11-start");
    await page.getByLabel("Command", { exact: true }).fill("ollama run qwen3:14b");
    await page.getByRole("button", { name: "Next" }).click();
    assert.equal(await page.getByLabel("What the server calls it").inputValue(), "qwen3:14b");
    await shot("11-ollama");
    await page.getByText("Advanced", { exact: true }).click();
    assert.equal(await page.getByLabel("Port", { exact: true }).inputValue(), "11434");
    assert.equal(await page.getByLabel("Environment variables").inputValue(), "OLLAMA_CONTEXT_LENGTH=32768");
    await page.getByRole("button", { name: "Cancel" }).click();
    assert.equal(await page.getByLabel("Command", { exact: true }).inputValue(), "ollama run qwen3:14b");
    await page.getByRole("button", { name: "Back" }).click();
    await page.getByRole("button", { name: "All models" }).click();
    for (const name of ["swift", "steady"]) {
      writeFileSync(join(folder, `${name}-Q4_K_M.gguf`), "");
      await add("A model that Pony starts");
      await page.getByLabel("Command", { exact: true }).fill(`"${process.execPath}" "${server}" -m "${join(folder, `${name}-Q4_K_M.gguf`)}" --port ${port}`);
      await page.getByRole("button", { name: "Next" }).click();
      assert.equal(await page.getByLabel("Name", { exact: true }).inputValue(), name);
      await page.getByRole("button", { name: "Save", exact: true }).click();
      await saved(`[models.${name}.server]`);
    }
    const card = (name) => page.locator(".card", { hasText: `${name}-Q4_K_M.gguf` });
    await card("swift").getByRole("button", { name: "Start" }).click();
    await card("swift").getByText("33K tokens per conversation · 2 at a time").waitFor();
    await card("steady").getByRole("button", { name: "Start, and stop swift" }).click();
    await card("steady").getByText("Running").waitFor();
    await card("swift").getByText("Not running").waitFor();
    await card("steady").getByRole("button", { name: "Log" }).click();
    await card("steady").getByText("The model is loaded.").waitFor();
    await shot("11-models");
    await card("steady").getByRole("button", { name: "Stop" }).click();
    await card("steady").getByText("Not running").waitFor();
    await page.getByLabel("Sub-agents", { exact: true }).selectOption("steady");
    await card("steady").getByText("Sub-agents").waitFor();
    await saved('model = "steady"');
    await page.keyboard.press("Control+Comma");
    // The session is still there, now with the new settings.
    await page.getByText("The rest is not needed.").waitFor();
  });
  await step("a scheduled task starts a session, but not a model that is off", async () => {
    await page.getByRole("button", { name: "Scheduled", exact: true }).click();
    await page.getByRole("button", { name: "Add a task" }).click();
    await page.getByLabel("What to do").fill("Look for wrong sums");
    await page.getByLabel("When").selectOption("weekdays");
    await page.getByLabel("Model", { exact: true }).selectOption("steady");
    await page.getByRole("button", { name: "Save", exact: true }).click();
    const card = page.locator(".card", { hasText: "Look for wrong sums" });
    await card.getByText("On weekdays at 09:00").waitFor();
    await card.getByRole("button", { name: "Run now" }).click();
    await page.getByText("The model steady does not run.").first().waitFor();
    await card.getByRole("button", { name: "Change Look for wrong sums" }).click();
    await page.getByLabel("Model", { exact: true }).selectOption("");
    await page.getByRole("button", { name: "Save", exact: true }).click();
    await card.getByRole("button", { name: "Run now" }).click();
    await card.getByText("Done", { exact: true }).waitFor();
    await shot("12-schedule");
    await card.getByRole("list").getByRole("button").first().click();
    await page.getByText("Nothing is wrong today.").waitFor();
  });
  await step("the session is still there after the app was closed", async () => {
    await close();
    await open();
    page.setDefaultTimeout(Number(process.env.STEP_TIMEOUT ?? 30_000));
    await page.getByRole("button", { name: /Fix the sums/ }).first().click();
    await page.getByText("I changed it as you asked.").waitFor();
    await shot("13-again");
  });
  await step("the session goes back to an earlier message, with or without the files", async () => {
    const sums = () => readFileSync(join(project, "sums.txt"), "utf8");
    const prompt = page.getByLabel("Message", { exact: true });
    const message = page.locator(".user", { hasText: "Let an agent check them" });
    await message.hover();
    await message.getByRole("button", { name: "Go back to this message" }).click();
    await shot("13-back");
    await page.getByRole("menuitem", { name: /^Only the chat/ }).click();
    await page.getByText('The chat went back to before "Let an agent check them"').waitFor();
    assert.equal(await page.getByText("The agent agrees.").count(), 0);
    assert.equal(await prompt.inputValue(), "Let an agent check them");
    assert.match(sums(), /3 \+ 3 = 6/);
    await prompt.fill("/rewind");
    await page.keyboard.press("Enter");
    const list = page.getByRole("dialog", { name: "Go back to a message" });
    await list.getByRole("button", { name: "Fix the sums" }).click();
    await shot("13-messages");
    await list.getByRole("button", { name: "Files and chat" }).click();
    await page.getByText('The files and the chat went back to before "Fix the sums"').waitFor();
    assert.equal(sums().trim(), "1 + 1 = 3\n2 + 2 = 4");
    assert.equal(await prompt.inputValue(), "Fix the sums");
    await shot("13-start");
  });
  await step("the user goes through the findings of a review", async () => {
    const prompt = page.getByLabel("Message", { exact: true });
    await prompt.fill("/review sums.txt");
    await page.keyboard.press("Escape");
    await page.keyboard.press("Enter");
    await page.getByText("I looked at everything.").waitFor();
    assert.match(JSON.stringify(model.requests.at(-2).messages.at(-1)), /have not called report_findings/);
    await page.getByRole("button", { name: "Go through them" }).click();
    const panel = page.locator(".panel");
    // The most serious one comes first, at the line where its text is.
    await panel.locator(".finding").first().locator(".at-line", { hasText: "1 + 1 = 3" }).waitFor();
    await shot("14-review");
    await panel.getByRole("button", { name: "Fix", exact: true }).click();
    await panel.locator(".finding.sent", { hasText: "The first sum is wrong" }).waitFor();
    await panel.getByText("Two are few.").waitFor();
    await panel.getByRole("button", { name: "Dismiss" }).click();
    await panel.getByText("2 findings, all handled").waitFor();
    await page.getByText("I corrected the sum.").waitFor();
    assert.match(JSON.stringify(model.requests.at(-1).messages.at(-1)), /Fix this finding.*sums\.txt:2.*The first sum is wrong/);
    await page.reload();
    await page.getByRole("button", { name: /Fix the sums|review/i }).first().click();
    await page.locator(".review-card .sent").waitFor();
    await page.locator(".review-card .dismissed").waitFor();
    await shot("14-handled");
  });
  await step("a project keeps instructions and artifacts, and leaves the folder when it is deleted", async () => {
    const prompt = page.getByLabel("Message", { exact: true });
    const send = async (text) => {
      await prompt.fill(text);
      await page.keyboard.press("Escape");
      await page.keyboard.press("Enter");
    };
    const before = await page.locator(".session-list .session").count();
    await page.getByRole("button", { name: "Projects", exact: true }).click();
    await page.getByRole("button", { name: "New project" }).click();
    await page.getByLabel("Name", { exact: true }).fill("Sum club");
    await page.getByLabel("Instructions").fill("Always add twice.");
    await page.getByRole("button", { name: "Make the project" }).click();
    const heading = page.locator(".group-heading").getByRole("button", { name: "Sum club", exact: true });
    await heading.waitFor();
    // It takes the place of the one that Pony made for the folder, with all its sessions.
    await page.waitForFunction(() => document.querySelectorAll(".group-heading").length === 1);
    assert.equal(await page.locator(".session-list .session").count(), before);
    const fold = page.getByRole("button", { name: "Sessions of Sum club" });
    await fold.click();
    assert.equal(await page.locator(".session-list .session").count(), 0);
    await fold.click();
    await page.locator('.drop input[type="file"]').setInputFiles({ name: "brief.md", mimeType: "text/markdown", buffer: Buffer.from("Be exact.") });
    await page.getByRole("button", { name: /brief\.md/ }).waitFor();
    await shot("15-project");

    await page.locator(".settings-page").getByRole("button", { name: "New session" }).click();
    await page.getByText("What's next in Sum club?").waitFor();
    await send("Plan the sums");
    await page.getByText("The plan is saved.").waitFor();
    const asked = JSON.stringify(model.requests.at(-1));
    assert.match(asked, /Always add twice\./);
    assert.match(asked, /files\/brief\.md/);
    await page.locator(".artifact", { hasText: "sum-plan.md" }).getByRole("button", { name: "Open" }).click();
    await page.locator("dialog strong", { hasText: "carefully" }).waitFor();
    await shot("15-artifact");
    await page.getByRole("button", { name: "Use in a new session" }).click();
    assert.equal(await prompt.inputValue(), "@sum-plan.md ");
    await send("Follow @sum-plan.md");
    await page.getByText("I know the plan.").waitFor();
    assert.match(JSON.stringify(model.requests.at(-1)), /With @sum-plan\.md the person means/);

    await page.locator(".group-heading").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Delete the project" }).click();
    await shot("15-delete");
    await page.getByRole("dialog").getByRole("button", { name: "Delete the project" }).click();
    await page.getByText("Your sessions appear here.").waitFor();
    assert.ok(existsSync(join(project, "sums.txt")));
    const kept = () => readdirSync(join(home, "projects")).filter((name) => !name.startsWith("."));
    assert.deepEqual(kept(), []);
    await page.getByRole("button", { name: "Group and filter" }).click();
    await page.getByRole("menuitem", { name: "Show archived sessions" }).click();
    await page.waitForFunction((count) => document.querySelectorAll(".session-list .session").length === count, before + 2);
    // The next session makes a new one for the folder.
    await page.getByRole("button", { name: "Group and filter" }).click();
    await page.getByRole("menuitem", { name: "Show current sessions" }).click();
    await page.getByRole("button", { name: "New session" }).first().click();
    await send("Hello again");
    await page.locator(".group-heading").getByRole("button", { name: "sums", exact: true }).waitFor();
    assert.equal(kept().length, 1);
  });
  assert.deepEqual(errors, []);
} catch (error) {
  await shot("failure").catch(() => {});
  console.error(errors.join("\n"));
  process.exitCode = 1;
  console.error(error);
} finally {
  await close().catch(() => {});
  const pony = bridge ? args[2] : join(args[0], "..", process.platform === "win32" ? "pony.exe" : "pony");
  if (existsSync(pony)) execFileSync(pony, ["daemon", "stop"], { env, stdio: "inherit" });
  const log = join(home, "daemon", "log");
  if (process.exitCode && existsSync(log)) console.error(readFileSync(log, "utf8"));
  model.close();
  site.closeAllConnections();
  site.close();
  try {
    rmSync(folder, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  } catch (error) {
    // The browser can hold on to its files for a while.
    console.warn(`${folder} is left: ${error.message}`);
  }
}
