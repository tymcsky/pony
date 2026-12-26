import { expect, test } from "vitest";
import { contextPerChat, freeName, joinWords, modelForm, modelTable, nameOfFile, nameOfModel, readMcpJson, readPairs, rolesOf, serverAddress, splitWords } from "./settings";

const ARGS = ["-m", "C:\\llama\\models\\Glimmer 1.5.gguf", "--host", "127.0.0.1", "--port", "8080", "--jinja", "--parallel", "2", "--no-kv-unified", "-ngl", "99", "-c", "196608", "--cache-type-k", "q8_0", "--cache-type-v", "q8_0", "--temp", "1.0", "--model-draft", "C:\\llama\\models\\dflash.gguf", "-ngld", "99", "--spec-type", "draft-dflash"];
const GLIMMER = { base_url: "http://127.0.0.1:8080", top_k: 64, images: false, server: { program: "C:\\llama\\llama-server.exe", args: ARGS } };

test("a model that nobody changed stays as it is", () => {
  const form = modelForm("glimmer", GLIMMER);
  expect(form).toMatchObject({ place: "local", context: "98304", slots: "2", layers: "99", cache: "q8_0", port: "8080" });
  expect(form.more).toBe("--host 127.0.0.1 --jinja --no-kv-unified --temp 1.0 -ngld 99 --spec-type draft-dflash");
  expect(modelTable(form, GLIMMER)).toEqual(GLIMMER);
  const cloud = { provider: "openai", base_url: "https://openrouter.ai/api/v1", api_key_env: "KEY", model: "qwen/qwen3-coder" };
  expect(modelTable(modelForm("cloud", cloud), cloud)).toEqual(cloud);
  const ollama = { base_url: "http://127.0.0.1:11434", server: { program: "ollama", args: ["serve"] } };
  expect(modelTable(modelForm("ollama", ollama), ollama)).toEqual(ollama);
  const vllm = { base_url: "http://127.0.0.1:8000/v1", provider: "openai", model: "a/b", server: { program: "docker", args: ["run", "-p", "8000:8000", "vllm/vllm-openai", "--model", "a/b", "--parallel", "2"], stop: ["docker", "stop", "x"], env: { HF_HOME: "/x" } } };
  expect(modelTable(modelForm("v", vllm), vllm)).toEqual(vllm);
  const rounded = { base_url: "http://127.0.0.1:8080", server: { args: ["-m", "a.gguf", "-c", "100000", "-np", "3", "--port", "8080"] } };
  expect(modelTable(modelForm("a", rounded), rounded)).toEqual(rounded);
});

test("more conversations at once get their own context", () => {
  const form = { ...modelForm("glimmer", GLIMMER), slots: "3", context: "65536", draft: "" };
  const { args } = modelTable(form, GLIMMER).server;
  expect(args.slice(args.indexOf("-c"), args.indexOf("-c") + 2)).toEqual(["-c", "196608"]);
  expect(contextPerChat(args)).toBe(65536);
  expect(joinWords(args)).not.toMatch(/draft|ngld/);
  const other = { ...form, more: "--jinja --temp 0.7", port: "8081" };
  const changed = modelTable(other, GLIMMER);
  expect(changed.base_url).toBe("http://127.0.0.1:8081");
  expect(joinWords(changed.server.args)).toContain("--jinja --temp 0.7");
  expect(changed.server.args).not.toContain("--host");
});

test("any model can get a file for pictures", () => {
  const before = { base_url: "http://127.0.0.1:8080", server: { args: ["-m", "a.gguf", "--jinja", "--port", "8080"] } };
  const form = { ...modelForm("a", before), vision: "C:\\My Models\\mmproj-a.gguf", visionOnProcessor: true };
  const table = modelTable(form, before);
  expect(table.server.args).toEqual([...before.server.args, "--mmproj", "C:\\My Models\\mmproj-a.gguf", "--no-mmproj-offload"]);
  const again = modelForm("a", table);
  expect(again).toMatchObject({ vision: form.vision, visionOnProcessor: true, more: "--jinja" });
  expect(modelTable(again, table)).toEqual(table);
  expect(modelTable({ ...again, visionOnProcessor: false }, table).server.args).not.toContain("--no-mmproj-offload");
  expect(modelTable({ ...again, vision: "" }, table)).toEqual(before);
  const online = { ...before, server: { args: [...before.server.args, "--mmproj-url", "https://x/y", "--no-mmproj-offload"] } };
  expect(modelForm("a", online).more).toBe("--jinja --mmproj-url https://x/y --no-mmproj-offload");
  expect(modelTable(modelForm("a", online), online)).toEqual(online);
});

test("a model can work without sub-agents", () => {
  const off = modelTable({ ...modelForm("glimmer", GLIMMER), subAgents: false }, GLIMMER);
  expect(off).toEqual({ ...GLIMMER, sub_agents: false });
  expect(modelTable(modelForm("glimmer", off), off)).toEqual(off);
  expect(modelTable({ ...modelForm("glimmer", off), subAgents: true }, off)).toEqual(GLIMMER);
});

test("mistakes in a model are explained", () => {
  const form = modelForm("x", {});
  const numbers = { ...form.numbers, top_k: "1.5" };
  expect(() => modelTable({ ...form, numbers }, {})).toThrow("Top K has to be a whole number.");
  expect(() => modelTable({ ...form, place: "server", url: "localhost" }, {})).toThrow("http://");
  expect(() => modelTable({ ...form, name: " " }, {})).toThrow("name");
});

test("a file gives a model its name", () => {
  expect(nameOfFile("C:\\llama\\models\\Muse-Glimmer-1.5-UD-Q4_K_XL.gguf")).toBe("muse-glimmer-1.5");
  expect(nameOfFile("/models/big-Q8_0-00001-of-00003.gguf")).toBe("big");
  expect(nameOfFile("C:\\llama\\start-inkling-2-mini.cmd")).toBe("start-inkling-2-mini");
  expect(freeName("a", ["a", "a-2"])).toBe("a-3");
});

test("words with spaces survive", () => {
  const words = ["-m", "C:\\My Models\\a.gguf", "", "it's", '{"a":1}', `cd "it's here" && run`];
  expect(splitWords(joinWords(words))).toEqual(words);
});

test("the usual JSON for MCP servers is read", () => {
  const text = '"docs": { "command": "npx", "args": ["-y", "docs"], "env": { "KEY": "1" } },';
  const docs = { command: "npx", args: ["-y", "docs"], env: { KEY: "1" } };
  expect(readMcpJson(text)).toEqual({ docs });
  expect(readMcpJson(`{"mcpServers": {${text.slice(0, -1)}}}`)).toEqual({ docs });
  expect(() => readMcpJson('{"a": {}}')).toThrow("neither");
  expect(readPairs("Authorization: Bearer a:b\n", ":")).toEqual({ Authorization: "Bearer a:b" });
});

test("another server only gets its port changed", () => {
  const docker = { base_url: "http://127.0.0.1:8000/v1", provider: "openai", server: { program: "docker", args: ["run", "-p", "127.0.0.1:8000:8000", "x"] } };
  const moved = modelTable({ ...modelForm("d", docker), port: "9000" }, docker);
  expect(moved.base_url).toBe("http://127.0.0.1:9000/v1");
  expect(moved.server.args).toEqual(["run", "-p", "127.0.0.1:9000:8000", "x"]);
  const ollama = { base_url: "http://127.0.0.1:11434/v1", provider: "openai", server: { program: "ollama", args: ["serve"] } };
  expect(modelTable({ ...modelForm("o", ollama), port: "9000" }, ollama).server.env).toEqual({ OLLAMA_HOST: "127.0.0.1:9000" });
});

test("an address can be written in many ways", () => {
  expect(serverAddress("192.168.1.20:11434")).toBe("http://192.168.1.20:11434/v1");
  expect(serverAddress("http://localhost:1234/")).toBe("http://localhost:1234/v1");
  expect(serverAddress("api.example.com")).toBe("https://api.example.com/v1");
  expect(serverAddress("https://openrouter.ai/api/v1/chat/completions")).toBe("https://openrouter.ai/api/v1");
  expect(nameOfModel("qwen/qwen3-coder")).toBe("qwen3-coder");
  expect(nameOfModel("C:\\models\\Big-Q4_K_M.gguf")).toBe("big");
});

test("everything that names a model is found", () => {
  const values = { model: "small", advisor: "cloud", agents: { model: "small" }, auto: { model: "cloud" } };
  expect(rolesOf(values, "cloud")).toEqual([["auto", "model"], ["advisor"]]);
  expect(rolesOf(values, "small")).toEqual([["model"], ["agents", "model"]]);
  expect(rolesOf({}, "small")).toEqual([]);
});
