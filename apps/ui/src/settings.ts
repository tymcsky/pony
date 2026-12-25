// What the settings screen knows about the settings file and about the commands of local servers.
// Nothing here talks to Pony.

export type Table = Record<string, any>;
export type Path = string[];

/** The options of llama-server that have a field of their own, with all of their names. */
export const OPTIONS = {
  file: ["-m", "--model"],
  context: ["-c", "--ctx-size"],
  slots: ["-np", "--parallel"],
  layers: ["-ngl", "--gpu-layers", "--n-gpu-layers"],
  cacheK: ["-ctk", "--cache-type-k"],
  cacheV: ["-ctv", "--cache-type-v"],
  draft: ["-md", "--model-draft"],
  vision: ["-mm", "--mmproj"],
  port: ["--port"],
} as const;
export type Option = keyof typeof OPTIONS;

/** Options that mean nothing without a draft model. */
const ABOUT_DRAFT = ["-ngld", "--gpu-layers-draft", "--n-gpu-layers-draft", "-ctkd", "--cache-type-k-draft", "-ctvd", "--cache-type-v-draft", "--spec-type", "--spec-draft-n-max", "--spec-draft-n-min", "--draft-max", "--draft-min"];

/** Keeps the file for pictures out of the graphics memory. */
const VISION_ON_PROCESSOR = "--no-mmproj-offload";
/** Options that mean nothing without a file for pictures. */
const ABOUT_VISION = [VISION_ON_PROCESSOR, "--mmproj-offload", "-mmdev", "--mmproj-device", "--image-min-tokens", "--image-max-tokens"];

/** Whether an entry is the value of the option before it. Values can be negative numbers. */
const isValue = (arg: string | undefined) => arg !== undefined && (!arg.startsWith("-") || /^-\d/.test(arg));

export function readOption(args: string[], option: Option): string | undefined {
  const at = args.findLastIndex((arg) => (OPTIONS[option] as readonly string[]).includes(arg));
  return at >= 0 && isValue(args[at + 1]) ? args[at + 1] : undefined;
}

function without(args: string[], names: readonly string[]): string[] {
  const kept: string[] = [];
  for (let at = 0; at < args.length; at++) {
    if (!names.includes(args[at]!)) kept.push(args[at]!);
    else if (isValue(args[at + 1])) at++;
  }
  return kept;
}

/** Sets an option where it was, or at the end. An empty value takes it out. */
export function writeOption(args: string[], option: Option, value: string | undefined): string[] {
  const names = OPTIONS[option] as readonly string[];
  // The file for pictures can also come from an address, which is an option without a field.
  const hadVision = option === "vision" && args.some((arg) => names.includes(arg));
  if (!value) return without(args, [...names, ...(option === "draft" ? ABOUT_DRAFT : hadVision ? ABOUT_VISION : [])]);
  const at = args.findLastIndex((arg) => names.includes(arg));
  if (at < 0) return [...args, names.at(-1)!, value];
  return [...args.slice(0, at + 1), value, ...args.slice(at + (isValue(args[at + 1]) ? 2 : 1))];
}

/** The options without a field of their own. */
export function otherOptions(args: string[]): string[] {
  return without(args, [...Object.values(OPTIONS).flat(), ...(readOption(args, "vision") ? [VISION_ON_PROCESSOR] : [])]);
}

/** Splits a line at spaces outside of quotes. Backslashes are part of paths. */
export function splitWords(line: string): string[] {
  const words: string[] = [];
  for (const match of line.matchAll(/(?:[^\s"']+|"[^"]*"|'[^']*')+/g)) {
    words.push(match[0].replace(/"([^"]*)"|'([^']*)'/g, (_, double, single) => double ?? single));
  }
  return words;
}

export function joinWords(words: string[]): string {
  const quote = (word: string) => {
    if (word && !/[\s'"]/.test(word)) return word;
    if (!word.includes('"')) return `"${word}"`;
    if (!word.includes("'")) return `'${word}'`;
    return word.split('"').map((part) => `"${part}"`).join(`'"'`);
  };
  return words.map(quote).join(" ");
}

/** What a server gives each conversation. llama-server shares its context between the slots. */
export function contextPerChat(args: string[]): number | undefined {
  const total = Number(readOption(args, "context"));
  if (!total) return undefined;
  return Math.floor(total / sharedBy(args));
}

function sharedBy(args: string[]): number {
  const unified = args.includes("-kvu") || args.includes("--kv-unified");
  return unified ? 1 : Math.max(Number(readOption(args, "slots")) || 1, 1);
}

export type Place = "local" | "server" | "anthropic" | "openai" | "main";

/** A model as the form shows it. Numbers are texts here, because they can be empty. */
export interface ModelForm {
  name: string;
  place: Place;
  api: "anthropic" | "openai";
  url: string;
  keyVariable: string;
  /** What the server calls it. */
  model: string;
  program: string;
  file: string;
  context: string;
  slots: string;
  layers: string;
  cache: string;
  draft: string;
  /** Lines such as `NAME=value`. */
  env: string;
  /** The file with which the model sees pictures. */
  vision: string;
  /** Whether the processor reads pictures, and not the graphics card. */
  visionOnProcessor: boolean;
  port: string;
  more: string;
  effort: string;
  /** `true`, `false` or empty. */
  images: string;
  /** Whether sub-agents can work with it, and next to it on its server. */
  subAgents: boolean;
  numbers: Record<ModelNumber, string>;
}

export const MODEL_NUMBERS = [
  "context_tokens",
  "max_output_tokens",
  "max_thinking_tokens",
  "parallel_requests",
  "temperature",
  "top_p",
  "top_k",
  "min_p",
  "repeat_penalty",
  "presence_penalty",
  "input_price",
  "output_price",
] as const;
export type ModelNumber = (typeof MODEL_NUMBERS)[number];
const WHOLE: ModelNumber[] = ["context_tokens", "max_output_tokens", "max_thinking_tokens", "parallel_requests", "top_k"];

export function modelForm(name: string, table: Table): ModelForm {
  const all: string[] = table.server?.args ?? [];
  // The fields are for the options of llama-server, and the same names mean other things elsewhere.
  const args = isLlamaServer({ program: table.server?.program ?? "" }) ? all : [];
  const place: Place = table.server
    ? "local"
    : table.base_url
      ? "server"
      : table.provider === "openai"
        ? "openai"
        : table.provider
          ? "anthropic"
          : "main";
  const cacheK = readOption(args, "cacheK") ?? "";
  const cacheV = readOption(args, "cacheV") ?? "";
  // Two different ones have no choice in the form.
  const sameCache = cacheK === cacheV;
  const more = args === all ? otherOptions(all) : [...all];
  if (!sameCache) more.push(...(cacheK ? ["-ctk", cacheK] : []), ...(cacheV ? ["-ctv", cacheV] : []));
  return {
    name,
    place,
    api: table.provider === "openai" ? "openai" : "anthropic",
    url: table.base_url ?? "",
    keyVariable: table.api_key_env ?? "",
    model: table.model ?? "",
    program: table.server?.program ?? "",
    file: readOption(args, "file") ?? "",
    context: String(contextPerChat(args) ?? ""),
    slots: readOption(args, "slots") ?? "",
    layers: readOption(args, "layers") ?? "",
    cache: sameCache ? cacheK : "",
    draft: readOption(args, "draft") ?? "",
    env: writePairs(table.server?.env, "="),
    vision: readOption(args, "vision") ?? "",
    visionOnProcessor: args.includes(VISION_ON_PROCESSOR),
    port: readOption(args, "port") ?? portOf(table.base_url) ?? "",
    more: joinWords(more),
    effort: table.effort ?? "",
    images: String(table.images ?? ""),
    subAgents: table.sub_agents !== false,
    numbers: Object.fromEntries(MODEL_NUMBERS.map((key) => [key, String(table[key] ?? "")])) as Record<ModelNumber, string>,
  };
}

function portOf(url: string | undefined): string | undefined {
  try {
    return url ? new URL(url).port || undefined : undefined;
  } catch {
    return undefined;
  }
}

const NUMBER_NAMES: Record<ModelNumber, string> = {
  context_tokens: "The context limit",
  max_output_tokens: "The longest reply",
  max_thinking_tokens: "The thinking limit",
  parallel_requests: "Requests at once",
  temperature: "Temperature",
  top_p: "Top P",
  top_k: "Top K",
  min_p: "Min P",
  repeat_penalty: "Repeat penalty",
  presence_penalty: "Presence penalty",
  input_price: "The price for input",
  output_price: "The price for output",
};

/** The table for the settings file. Whatever the form does not show stays. Throws a message for the user. */
export function modelTable(form: ModelForm, before: Table): Table {
  const table: Table = { ...before };
  const put = (key: string, value: unknown) => {
    if (value === "" || value === undefined) delete table[key];
    else table[key] = value;
  };
  if (!form.name.trim()) throw new Error("Give the model a name.");
  put("model", form.model.trim());
  put("effort", form.effort);
  put("images", form.images && form.images === "true");
  if (form.subAgents !== (before.sub_agents !== false)) put("sub_agents", form.subAgents ? undefined : false);
  for (const key of MODEL_NUMBERS) {
    const text = form.numbers[key].trim();
    const value = Number(text);
    if (text && (!Number.isFinite(value) || (WHOLE.includes(key) && (!Number.isInteger(value) || value < 0)))) {
      throw new Error(`${NUMBER_NAMES[key]} has to be a ${WHOLE.includes(key) ? "whole " : ""}number.`);
    }
    put(key, text ? value : undefined);
  }
  for (const key of ["provider", "base_url", "api_key_env", "server"]) delete table[key];
  if (form.place === "anthropic" || form.place === "openai") table.provider = form.place;
  if (form.place === "server") {
    if (!/^https?:\/\/\S+$/.test(form.url.trim())) throw new Error("The address has to start with http:// or https://.");
    table.base_url = form.url.trim();
    if (form.api === "openai") table.provider = "openai";
    put("api_key_env", form.keyVariable.trim());
  }
  if (form.place === "local") {
    const port = form.port.trim() || "8080";
    if (!/^\d+$/.test(port)) throw new Error("The port has to be a number.");
    table.server = { ...before.server, args: serverArgs(form, before.server ?? {}, port) };
    const env = readPairs(form.env, "=");
    if (!isLlamaServer(form) && env.OLLAMA_HOST) env.OLLAMA_HOST = env.OLLAMA_HOST.replace(/:\d+(?=\/?$)/, `:${port}`);
    else if (/ollama/i.test(form.program) && port !== "11434") env.OLLAMA_HOST = `127.0.0.1:${port}`;
    if (Object.keys(env).length) table.server.env = env;
    else delete table.server.env;
    if (form.program.trim()) table.server.program = form.program.trim();
    else delete table.server.program;
    const version = form.api === "openai" ? "/v1" : "";
    table.base_url = `http://127.0.0.1:${port}${version}`;
    if (form.api === "openai") table.provider = "openai";
    if (before.api_key_env) table.api_key_env = before.api_key_env;
  }
  return table;
}

/** Other servers have other options, so the form only passes theirs on. */
export function isLlamaServer({ program }: Pick<ModelForm, "program">): boolean {
  const name = program.trim().split(/[\\/]/).at(-1)!.toLowerCase();
  return !name || (name.includes("llama") && !/^(ollama|ramalama|llama-swap)/.test(name));
}

/** Changes the port in the options of a server that Pony does not know. */
function withPort(args: string[], port: string): string[] {
  return args.map((arg, at) => {
    if (args[at - 1] === "--port") return port;
    if (arg.startsWith("--port=")) return `--port=${port}`;
    // The one of this computer, not the one in the container.
    if (["-p", "--publish"].includes(args[at - 1]!)) return arg.replace(/\d+(?=:\d+$)/, port);
    return arg;
  });
}

function serverArgs(form: ModelForm, server: Table, port: string): string[] {
  const before: string[] = server.args ?? [];
  const more = splitWords(form.more);
  // The order stays as it was, unless the other options were changed.
  const untouched = modelForm("", { server }).more === form.more;
  let args = untouched ? before : more;
  if (!isLlamaServer(form)) return form.port.trim() ? withPort(args, port) : args;
  // It was another server before, so its options are not in the fields.
  if (!isLlamaServer({ program: server.program ?? "" })) return writeOption(args, "port", port);
  const slots = form.slots.trim();
  for (const [name, text] of [["Context", form.context], ["Conversations at once", slots]] as const) {
    if (text && !/^[1-9]\d*$/.test(text.trim())) throw new Error(`${name} has to be a whole number.`);
  }
  args = writeOption(args, "file", form.file.trim());
  args = writeOption(args, "slots", slots);
  // A rounded value would change the total although nobody touched it.
  if (form.context.trim() !== String(contextPerChat(args) ?? "")) {
    args = writeOption(args, "context", form.context.trim() && String(Number(form.context) * sharedBy(args)));
  }
  args = writeOption(args, "layers", form.layers.trim());
  if (form.cache || !/-ct[kv]\b|--cache-type-[kv]\b/.test(form.more)) {
    args = writeOption(writeOption(args, "cacheK", form.cache), "cacheV", form.cache);
  }
  args = writeOption(args, "draft", form.draft.trim());
  args = writeOption(args, "vision", form.vision.trim());
  if (form.vision.trim() && form.visionOnProcessor !== args.includes(VISION_ON_PROCESSOR)) {
    args = form.visionOnProcessor ? [...args, VISION_ON_PROCESSOR] : without(args, [VISION_ON_PROCESSOR]);
  }
  return writeOption(args, "port", port);
}

/** A name for the model in a file, without the parts that only say how it was packed. */
export function nameOfFile(path: string): string {
  const file = path.split(/[\\/]/).at(-1) ?? path;
  const name = file.replace(/\.(gguf|cmd|bat|ps1|sh|exe)$/i, "").replace(/-\d{5}-of-\d{5}$/, "");
  return name.replace(/[-_.](?:ud-)?(?:i?q\d\w*|bf16|f16|f32)$/i, "").toLowerCase().replace(/\s+/g, "-");
}

export function freeName(name: string, taken: string[]): string {
  if (!name || !taken.includes(name)) return name;
  let number = 2;
  while (taken.includes(`${name}-${number}`)) number++;
  return `${name}-${number}`;
}

/** Online services that have a way to be named in the settings. */
export const SERVICES: Record<string, { name: string; table: Table }> = {
  openrouter: { name: "OpenRouter", table: { provider: "openai", base_url: "https://openrouter.ai/api/v1" } },
  openai: { name: "OpenAI", table: { provider: "openai" } },
  anthropic: { name: "Anthropic", table: { provider: "anthropic" } },
};

/** Where servers are if nobody chose another port. */
export const USUAL_SERVERS = [
  { name: "Ollama", port: 11434 },
  { name: "LM Studio", port: 1234 },
  { name: "llama-server", port: 8080 },
  { name: "vLLM", port: 8000 },
];

/** Makes an address for the OpenAI API out of what people write or copy. */
export function serverAddress(text: string): string {
  let address = text.trim().replace(/\/(chat\/completions|models)?\/*$/, "");
  if (!/^https?:\/\//.test(address)) {
    const host = address.split(/[:/]/)[0]!;
    const isNear = !host.includes(".") || /^[\d.]+$/.test(host) || host.endsWith(".local");
    address = `${isNear ? "http" : "https"}://${address}`;
  }
  return /^https?:\/\/[^/]+$/.test(address) ? `${address}/v1` : address;
}

/** A short name for what a server calls its model, which can be a path. */
export const nameOfModel = (id: string) => (/\.gguf$/i.test(id) ? nameOfFile(id) : id.split("/").at(-1)!);

/** A good start for a model file on a computer with a graphics card. */
export const newLocalModel = (file: string, program: string): Table => ({
  base_url: "http://127.0.0.1:8080",
  server: { ...(program ? { program } : {}), args: ["-m", file, "--jinja", "-c", "32768", "-np", "1", "-ngl", "99"] },
});

/** Splits lines such as `KEY=value` or `Name: value`. */
export function readPairs(text: string, sign: "=" | ":"): Record<string, string> {
  const pairs: Record<string, string> = {};
  for (const line of text.split("\n").filter((line) => line.trim())) {
    const at = line.indexOf(sign);
    if (at < 1) throw new Error(`There is no ${sign} in "${line.trim()}".`);
    pairs[line.slice(0, at).trim()] = line.slice(at + 1).trim();
  }
  return pairs;
}
export const writePairs = (pairs: Record<string, string> | undefined, sign: "=" | ":") =>
  Object.entries(pairs ?? {})
    .map(([name, value]) => `${name}${sign}${sign === ":" ? " " : ""}${value}`)
    .join("\n");

/** Reads the JSON that most MCP servers have in their instructions. */
export function readMcpJson(text: string): Record<string, Table> {
  let json: any;
  try {
    json = JSON.parse(text);
  } catch {
    // Often only the part inside of the braces is copied.
    try {
      json = JSON.parse(`{${text.trim().replace(/,$/, "")}}`);
    } catch {
      throw new Error("This is not valid JSON.");
    }
  }
  const servers = json?.mcpServers ?? json?.servers ?? (json?.command || json?.url ? { server: json } : json);
  const found: Record<string, Table> = {};
  for (const [name, server] of Object.entries<any>(servers ?? {})) {
    if (!server || (typeof server.command !== "string" && typeof server.url !== "string")) {
      throw new Error(`"${name}" has neither a command nor a url.`);
    }
    const table: Table = server.url ? { url: server.url } : { command: server.command };
    if (!server.url && server.args?.length) table.args = server.args.map(String);
    const pairs = server.url ? server.headers : server.env;
    if (pairs && Object.keys(pairs).length) table[server.url ? "headers" : "env"] = pairs;
    if (server.disabled) table.enabled = false;
    found[name] = table;
  }
  if (Object.keys(found).length === 0) throw new Error("There is no MCP server in this text.");
  return found;
}

/** The value at a path in the settings. */
export function at(values: Table, path: Path): any {
  return path.reduce<any>((value, name) => value?.[name], values);
}

/** The settings that choose a model by its name. */
const MODEL_ROLES: Path[] = [["model"], ["agents", "model"], ["auto", "model"], ["advisor"]];

/** Which of them name this model. They have to change when it gets another name or goes away. */
export const rolesOf = (values: Table, name: string): Path[] => MODEL_ROLES.filter((path) => at(values, path) === name);
