import assert from "node:assert/strict";
import { load, points } from "../../lib/check.mjs";

const { evaluate, FormulaError } = await load("formula.js");
const is = (text, value, variables) => assert.deepEqual(evaluate(text, variables), value, text);
const fails = (text, position, variables) =>
  assert.throws(
    () => evaluate(text, variables),
    (error) => error instanceof FormulaError && error.position === position,
    `${text} has to fail at ${position}`,
  );

await points({
  "numbers and their order"() {
    is("1 + 2 * 3", 7);
    is("(1 + 2) * 3 - .5", 8.5);
    is("10 - 4 - 3", 3);
    is("7 % 4 * 2", 6);
    is("1e3 / 4", 250);
  },
  "powers and signs"() {
    is("2^3^2", 512);
    is("-2^2", -4);
    is("2^-1", 0.5);
    is("2 * -3", -6);
    is("--2", 2);
  },
  texts() {
    is(String.raw`"a\"b" + "\\\n"`, 'a"b\\\n');
    is('len("abc") + 1', 4);
  },
  "comparisons and logic"() {
    is("1 + 1 == 2 and 3 > 2", true);
    is("not 1 == 2", true);
    is("not true or true", true);
    is("true or false and false", true);
    is('1 == "1"', false);
    is('1 != "1"', true);
    is("1 < 2 == true", true);
  },
  choices() {
    is("false ? 1 : true ? 2 : 3", 2);
    is("true ? false ? 1 : 2 : 3", 2);
    is("1 < 2 or false ? 5 : 6", 5);
  },
  "parts that are not needed"() {
    is("false and 1/0 == 1", false);
    is("true or missing", true);
    is("true ? 1 : 1/0", 1);
    is("if(false, 1/0, 2)", 2);
  },
  names() {
    is("order.total * tax", 12, { order: { total: 10 }, tax: 1.2 });
    is("max + max(1, 2)", 12, { max: 10 });
    is("android + nothing", 3, { android: 1, nothing: 2 });
  },
  functions() {
    is("min(3, 1, 2) + max(4)", 5);
    is("round(2.567, 2)", 2.57);
    is("round(2.5)", 3);
  },
  "positions in the text"() {
    fails("1 + ", 4);
    fails("1 + * 2", 4);
    fails("(1 + 2", 6);
    fails("1 2", 2);
    fails('1 + "abc', 4);
    fails("2 $ 3", 2);
    fails("", 0);
    fails("true ? 1", 8);
  },
  "names that do not exist"() {
    fails("1 + price", 4);
    fails("a.b", 0, { a: {} });
    fails("constructor", 0);
    fails("a.toString", 0, { a: {} });
    fails("2 * other(1)", 4);
    fails("toString()", 0);
  },
  "wrong types and zero"() {
    fails('1 + "a"', 2);
    fails("4 / (2 - 2)", 2);
    fails("4 % 0", 2);
    fails("not 1", 0);
    fails("1 ? 2 : 3", 2);
    fails('-"a"', 0);
    fails('1 + len(5)', 4);
    fails('"a" < "b"', 4);
  },
  "wrong numbers of values"() {
    fails("1 + min()", 4);
    fails("len(\"a\", \"b\")", 0);
    fails("if(true, 1)", 0);
  },
});
