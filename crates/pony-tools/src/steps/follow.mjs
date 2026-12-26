// Steps through a program from some places on, and writes down each line of the project's code that runs there,
// with the values that it reads. Each line of the result is one step, in JSON.
import { appendFileSync, readFileSync } from "node:fs";
import { Session } from "node:inspector/promises";
import { sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { workerData } from "node:worker_threads";

const { root, places, out, ready } = workerData;
const MAX_STEPS = 3000;
const MAX_STEPS_OF_ONE = 500;
const MAX_VALUES = 10;
const MAX_CHARS = 80;
const MAX_CALLS = 6;
const MAX_CALL_MS = 100;
const WORDS = new Set(
  ("await break case catch class const continue default delete do else export false finally for function if in " +
    "instanceof let new null of return super switch this throw true try typeof var void while yield").split(" "),
);

/** Parts of the language, whose content says nothing. */
const BUILT_IN = new Set("Array Buffer Date JSON Math Number Object Promise String console globalThis process".split(" "));

/** They give something else each time. */
const CHANGING = new Set(["random", "now"]);

const session = new Session();
const scripts = new Map();
/** The place that belongs to each breakpoint. */
const starts = new Map();
/** The place that is followed now, and how deep it is in the program. */
let now = null;
let runs = 0;
let steps = 0;

function ownPath({ url, sourceMapURL }) {
  // The lines of code that was translated are not those of the file.
  if (!url.startsWith("file:") || sourceMapURL) return null;
  const path = fileURLToPath(url);
  const isOwn = path.startsWith(root + sep) && !path.includes(`${sep}node_modules${sep}`);
  return isOwn ? path : null;
}

function lineAt({ scriptId, lineNumber }) {
  const script = scripts.get(scriptId);
  if (!script) return null;
  script.lines ??= readFileSync(script.path, "utf8").split(/\r?\n/);
  const text = script.lines[lineNumber];
  return text === undefined ? null : { path: script.path, line: lineNumber + 1, text: text.trim() };
}

/** What a line reads: names, and parts such as `a.b` and `a[b]`. Calls are left out. */
function readsOf(line) {
  const code = line
    .replace(/(["'`])(?:\\.|(?!\1).)*\1/g, '""')
    .replace(/\/\/.*$/, "")
    // These names have no value yet.
    .replace(/\b(?:const|let|var)\b[^=]*?(?:=|\bof\b|\bin\b)/g, "");
  const found = code.matchAll(/(?<![\w$.])[A-Za-z_$][\w$]*(?:\.[\w$]+|\[([^[\]()]*)\])*(?![\w$(:])/g);
  const names = [];
  for (const [name, index] of found) {
    if (index && /^[A-Za-z_$][\w$]*$/.test(index)) names.push(index);
    names.push(name);
  }
  return [...new Set(names)].filter((name) => !WORDS.has(name) && !BUILT_IN.has(name)).slice(0, MAX_VALUES);
}

/** The line with other signs in its texts, patterns and comments, so that each bracket left belongs to the code. */
function onlyCode(line) {
  let code = "";
  for (let at = 0; at < line.length; ) {
    const isPattern = /(?:^|[=(,:[!&|?{};+]|\breturn)\s*$/.test(code);
    const text =
      /^(["'`])(?:\\.|(?!\1).)*\1/.exec(line.slice(at)) ??
      /^\/\/.*/.exec(line.slice(at)) ??
      (isPattern ? /^\/(?:\\.|\[(?:\\.|[^\]])*\]|[^/\\[])+\/\w*/.exec(line.slice(at)) : null);
    // There can be code in this one.
    const sign = text?.[0].startsWith("`") && text[0].includes("${") ? "@" : "#";
    code += text ? sign.repeat(text[0].length) : line[at];
    at += text?.[0].length ?? 1;
  }
  return code;
}

/** Where the brackets end that begin at a place, or -1. */
function endOfBrackets(code, start) {
  let depth = 0;
  for (let at = start; at < code.length; at += 1) {
    if ("([{".includes(code[at])) depth += 1;
    if (")]}".includes(code[at]) && --depth === 0) return at + 1;
  }
  return -1;
}

/** The calls of methods in a line, such as `a.b(1)` and `a.b(1).c(2)`. The steps go into other calls anyway. */
function callsOf(line) {
  const code = onlyCode(line);
  const calls = [];
  for (const { 0: first, index: start } of code.matchAll(/(?<![\w$.#@])[A-Za-z_$][\w$]*/g)) {
    if (WORDS.has(first) && first !== "this") continue;
    let at = start + first.length;
    let last = BUILT_IN.has(first) ? { name: first, start } : null;
    while (at > 0 && at < code.length) {
      const part = /^\??\.([A-Za-z_$][\w$]*)/.exec(code.slice(at));
      if (part) {
        last = { name: part[1], start: at };
        at += part[0].length;
        continue;
      }
      const isCall = code[at] === "(";
      const open = at;
      if ((!isCall && code[at] !== "[") || (isCall && !last)) break;
      at = endOfBrackets(code, at);
      if (at < 0 || (isCall && CHANGING.has(last.name))) break;
      if (isCall && last.name !== first) {
        const isLater = calls.some((call) => call.start === start);
        calls.push({
          expression: line.slice(start, at),
          name: line.slice(isLater ? last.start : start, at),
          start,
          owner: line.slice(start, last.start),
          // Only names, numbers, texts and patterns.
          isPlain: /^\([\w$#\s,.-]*\)$/.test(code.slice(open, at)),
        });
      }
      last = null;
    }
  }
  return calls.slice(0, MAX_CALLS);
}

async function valueOf(frame, expression, canChange = false) {
  const { result, exceptionDetails } = await session.post("Debugger.evaluateOnCallFrame", {
    callFrameId: frame.callFrameId,
    expression,
    throwOnSideEffect: !canChange,
    silent: true,
    generatePreview: true,
    timeout: MAX_CALL_MS,
  });
  return exceptionDetails || result.type === "function" ? null : result;
}

async function valuesAt(frame, line) {
  const values = [];
  for (const expression of readsOf(line)) {
    const result = await valueOf(frame, expression);
    if (result) values.push([expression, shown(result)]);
  }
  const known = new Map();
  for (const { expression, name, owner, isPlain } of callsOf(line)) {
    // For V8, a pattern in a call changes something. The methods of texts and numbers never do.
    const value = isPlain ? (known.get(owner) ?? (await valueOf(frame, owner))) : null;
    const result = await valueOf(frame, expression, ["string", "number"].includes(value?.type));
    if (result) known.set(expression, result);
    const isClear = result && (["string", "number", "boolean"].includes(result.type) || result.subtype === "array");
    if (isClear) values.push([clip(name), shown(result)]);
  }
  return values;
}

function shown({ type, value, unserializableValue, preview, description }) {
  if (type === "string") return clip(JSON.stringify(value));
  if (type === "undefined") return "undefined";
  if (!preview) return clip(String(unserializableValue ?? description ?? value));
  const isList = preview.subtype === "array";
  if (preview.subtype && !isList) return clip(preview.description);
  const properties = preview.properties.filter((part) => part.type !== "function" && part.type !== "accessor");
  const parts = properties.map((part) => {
    const text = part.type === "string" ? JSON.stringify(part.value) : part.value;
    return isList ? text : `${part.name}: ${text}`;
  });
  if (preview.overflow) parts.push("…");
  return clip(isList ? `[${parts.join(", ")}]` : `{ ${parts.join(", ")} }`);
}

function clip(text) {
  return text.length > MAX_CHARS ? `${text.slice(0, MAX_CHARS)}…` : text;
}

async function step({ callFrames, hitBreakpoints }) {
  const depth = callFrames.length;
  steps += 1;
  // The debugger goes on without it.
  if (steps > MAX_STEPS) return "Debugger.disable";
  const from = hitBreakpoints?.map((id) => starts.get(id)).find(Boolean);
  if (from && (!now || depth <= now.depth)) {
    runs += 1;
    now = { run: runs, from, depth, steps: 0 };
  }
  if (!now || depth < now.depth || ++now.steps > MAX_STEPS_OF_ONE) {
    now = null;
    return "Debugger.resume";
  }
  const line = depth > now.depth || now.from.inside ? lineAt(callFrames[0].location) : null;
  if (line) {
    const values = await valuesAt(callFrames[0], line.text);
    appendFileSync(out, `${JSON.stringify({ run: now.run, from: now.from, ...line, values })}\n`);
  }
  return "Debugger.stepInto";
}

// Waiting for a message does not keep a thread.
setInterval(() => {}, 1000);
session.connectToMainThread();
session.on("Debugger.scriptParsed", ({ params }) => {
  const path = ownPath(params);
  if (path) scripts.set(params.scriptId, { path });
});
session.on("Debugger.paused", async ({ params }) => {
  // Without an answer, the program would stand still.
  const next = await step(params).catch(() => "Debugger.disable");
  await session.post(next);
});
await session.post("Debugger.enable");
await session.post("Debugger.setBlackboxPatterns", { patterns: ["^node:", "/node_modules/", "^$"] });
for (const place of places) {
  const { breakpointId } = await session.post("Debugger.setBreakpointByUrl", {
    url: pathToFileURL(place.path).href,
    lineNumber: place.line - 1,
    columnNumber: place.column,
  });
  starts.set(breakpointId, place);
}
Atomics.store(ready, 0, 1);
