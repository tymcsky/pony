import assert from "node:assert/strict";
import test from "node:test";
import { slug } from "../src/slug.js";

test("slug", () => {
  assert.equal(slug("Hello World"), "hello-world");
  assert.equal(slug("Crème Brûlée"), "creme-brulee");
  assert.equal(slug("a  &  b"), "a-b");
  assert.equal(slug("(a)"), "a");
  assert.equal(slug("x".repeat(60)), "x".repeat(40));
  assert.equal(slug("?!"), "untitled");
});
