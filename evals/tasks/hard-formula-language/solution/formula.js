export class FormulaError extends Error {
  constructor(message, position) {
    super(message);
    this.name = "FormulaError";
    this.position = position;
  }
}

const fail = (message, position) => {
  throw new FormulaError(message, position);
};
const TOKEN = /(?<number>(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?)|(?<text>"(?:[^"\\]|\\["\\n])*")|(?<name>[A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*)|(?<sign><=|>=|==|!=|[-+*/%^<>?:(),])/y;
const WORDS = ["and", "or", "not", "true", "false"];

function tokens(text) {
  const found = [];
  let at = 0;
  for (;;) {
    while (/\s/.test(text[at] ?? "")) at++;
    if (at >= text.length) break;
    TOKEN.lastIndex = at;
    const match = TOKEN.exec(text);
    if (!match) fail("unexpected sign", badStart(text, at));
    const { number, text: quoted, name, sign } = match.groups;
    if (number !== undefined) found.push({ kind: "value", value: Number(number), at });
    else if (quoted !== undefined) {
      const value = quoted.slice(1, -1).replace(/\\(.)/g, (_, c) => (c === "n" ? "\n" : c));
      found.push({ kind: "value", value, at });
    } else if (WORDS.includes(name)) {
      if (name === "true" || name === "false") found.push({ kind: "value", value: name === "true", at });
      else found.push({ kind: name, at });
    } else if (name !== undefined) found.push({ kind: "name", name, at });
    else found.push({ kind: sign, at });
    at = TOKEN.lastIndex;
  }
  found.push({ kind: "end", at: text.length });
  return found;
}

const badStart = (_, at) => at;

const type = (value) => typeof value;
function numbers(a, b, at) {
  if (type(a) !== "number" || type(b) !== "number") fail("this needs numbers", at);
}
function bool(value, at) {
  if (type(value) !== "boolean") fail("this needs true or false", at);
  return value;
}

const BINARY = [
  [["or"]],
  [["and"]],
  ["not"],
  [["==", "!="]],
  [["<", "<=", ">", ">="]],
  [["+", "-"]],
  [["*", "/", "%"]],
];

function apply(kind, a, b, at) {
  if (kind === "==") return a === b;
  if (kind === "!=") return a !== b;
  if (kind === "+" && type(a) === "string" && type(b) === "string") return a + b;
  numbers(a, b, at);
  if ((kind === "/" || kind === "%") && b === 0) fail("division by zero", at);
  switch (kind) {
    case "+": return a + b;
    case "-": return a - b;
    case "*": return a * b;
    case "/": return a / b;
    case "%": return a % b;
    case "^": return a ** b;
    case "<": return a < b;
    case "<=": return a <= b;
    case ">": return a > b;
    default: return a >= b;
  }
}

const FUNCTIONS = {
  min: { count: [1, Infinity], types: "number", run: Math.min },
  max: { count: [1, Infinity], types: "number", run: Math.max },
  round: { count: [1, 2], types: "number", run: (x, digits = 0) => Math.round(x * 10 ** digits) / 10 ** digits },
  len: { count: [1, 1], types: "string", run: (text) => text.length },
  if: { count: [3, 3] },
};

/** Each part of a formula becomes a function that works it out. */
export function evaluate(text, variables = {}) {
  const list = tokens(text);
  let next = 0;
  const peek = () => list[next].kind;
  const take = (kind) => {
    if (peek() !== kind) fail(`expected ${kind}`, list[next].at);
    return list[next++];
  };

  function choice() {
    const condition = level(0);
    if (peek() !== "?") return condition;
    const { at } = take("?");
    const yes = choice();
    take(":");
    const no = choice();
    return () => (bool(condition(), at) ? yes() : no());
  }

  function level(index) {
    if (index === BINARY.length) return sign();
    const [kinds] = BINARY[index];
    if (kinds === "not") {
      if (peek() !== "not") return level(index + 1);
      const { at } = take("not");
      const value = level(index);
      return () => !bool(value(), at);
    }
    let left = level(index + 1);
    while (kinds.includes(peek())) {
      const { kind, at } = list[next++];
      const [a, b] = [left, level(index + 1)];
      if (kind === "and") left = () => bool(a(), at) && bool(b(), at);
      else if (kind === "or") left = () => bool(a(), at) || bool(b(), at);
      else left = () => apply(kind, a(), b(), at);
    }
    return left;
  }

  function sign() {
    if (peek() !== "-") return power();
    const { at } = take("-");
    const value = sign();
    return () => {
      const number = value();
      numbers(number, 0, at);
      return -number;
    };
  }

  function power() {
    const base = atom();
    if (peek() !== "^") return base;
    const { at } = take("^");
    const exponent = sign();
    return () => apply("^", base(), exponent(), at);
  }

  function atom() {
    const token = list[next];
    if (token.kind === "value") {
      next++;
      return () => token.value;
    }
    if (token.kind === "(") {
      next++;
      const inside = choice();
      take(")");
      return inside;
    }
    if (token.kind !== "name") fail("expected a value", token.at);
    next++;
    return peek() === "(" ? call(token) : () => variable(token);
  }

  function variable({ name, at }) {
    let value = variables;
    for (const part of name.split(".")) {
      if (value === null || typeof value !== "object" || !Object.hasOwn(value, part)) fail(`no ${name}`, at);
      value = value[part];
    }
    return value;
  }

  function call({ name, at }) {
    take("(");
    const args = [];
    if (peek() !== ")") {
      args.push(choice());
      while (peek() === ",") {
        next++;
        args.push(choice());
      }
    }
    take(")");
    return () => {
      if (!Object.hasOwn(FUNCTIONS, name)) fail(`no function ${name}`, at);
      const { count, types, run } = FUNCTIONS[name];
      if (args.length < count[0] || args.length > count[1]) fail("wrong number of values", at);
      if (name === "if") return bool(args[0](), at) ? args[1]() : args[2]();
      const values = args.map((arg) => arg());
      if (values.some((value) => typeof value !== types)) fail(`${name} needs ${types}s`, at);
      return run(...values);
    };
  }

  const whole = choice();
  take("end");
  return whole();
}
