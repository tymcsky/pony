//! Writes a program that calls functions of the project and says what they give.

use super::{Example, literal};

/// Begins each line with a result. What the project prints itself has other lines.
pub const MARK: &str = "@pony-example";

const JAVASCRIPT: &str = r"
import { writeSync } from 'node:fs';
import { inspect, isDeepStrictEqual } from 'node:util';
// Such spaces look like any other.
const show = (value) => inspect(value, { depth: 5, breakLength: Infinity })
  .replace(/[\u00a0\u2009\u202f]/g, (c) => '\\u' + c.charCodeAt(0).toString(16).padStart(4, '0'));
// Node puts names from the program into some errors byte by byte, so that a euro sign becomes three odd signs.
const readable = (text) => {
  if (/[^\u0000-\u00ff]/.test(text)) return text;
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(Buffer.from(text, 'latin1'));
  } catch {
    return text;
  }
};
const isNear = (a, b) => typeof a === 'number' && typeof b === 'number' && Math.abs(a - b) < 1e-9 * Math.abs(b);
for (const [index, [file, name, given, wanted]] of tries.entries()) {
  let f;
  try {
    const module = await import(file);
    f = module[name] ?? module.default?.[name];
  } catch {}
  if (typeof f !== 'function') continue;
  let text;
  try {
    const got = await f(...given());
    text = isDeepStrictEqual(got, wanted()) || isNear(got, wanted()) ? 'ok' : 'gives ' + show(got);
  } catch (error) {
    text = 'fails with ' + readable(String(error).split('\n')[0]);
  }
  writeSync(1, `\n${mark} ${index} ${text}\n`);
}
process.exit(0);
";

const PYTHON: &str = r"
import asyncio, importlib, inspect, math, os, sys
sys.path[:0] = ['src', '.']
sys.stdout.reconfigure(encoding='utf-8')

def is_near(a, b):
    return type(a) in (int, float) and type(b) in (int, float) and math.isclose(a, b)

def show(value):
    # Such spaces look like any other.
    return ''.join('\\u%04x' % ord(c) if c in '\u00a0\u2009\u202f' else c for c in repr(value))

for index, (file, name, given, wanted) in enumerate(tries):
    try:
        f = getattr(importlib.import_module(file), name)
    except BaseException:
        continue
    try:
        got = f(*given())
        if inspect.iscoroutine(got):
            got = asyncio.run(got)
        text = 'ok' if got == wanted() or is_near(got, wanted()) else 'gives ' + show(got)
    except BaseException as error:
        text = 'fails with %s: %s' % (type(error).__name__, str(error).split('\n')[0])
    print('\n%s %d %s' % (mark, index, text), flush=True)
os._exit(0)
";

/// `files` has the place of the function for each example, as an import names it.
pub fn javascript(examples: &[(String, Example)]) -> String {
    let tries = examples.iter().map(|(file, example)| {
        let (given, wanted) = values(example, false);
        let file = serde_json::Value::from(file.as_str());
        format!(
            "  [{file}, '{}', () => [{given}], () => ({wanted})],\n",
            example.name
        )
    });
    let tries: String = tries.collect();
    format!("const mark = '{MARK}';\nconst tries = [\n{tries}];{JAVASCRIPT}")
}

pub fn python(examples: &[(String, Example)]) -> String {
    let tries = examples.iter().map(|(module, example)| {
        let (given, wanted) = values(example, true);
        let name = &example.name;
        format!("    ('{module}', '{name}', lambda: [{given}], lambda: {wanted}),\n")
    });
    let tries: String = tries.collect();
    format!("mark = '{MARK}'\ntries = [\n{tries}]\n{PYTHON}")
}

fn values(example: &Example, is_python: bool) -> (String, String) {
    let written = |value: &str| literal::written(value, is_python);
    (written(&example.arguments), written(&example.wanted))
}
