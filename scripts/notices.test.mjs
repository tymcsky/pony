import assert from "node:assert/strict";
import test from "node:test";
import { notices, shipped } from "./notices.mjs";

test("leaves out what only tests and builds use", () => {
  const dep = (pkg, kind) => ({ pkg, dep_kinds: [{ kind }] });
  const found = shipped({
    packages: [{ id: "pony", source: null }, { id: "a", source: "x" }, { id: "b", source: "x" }],
    resolve: {
      nodes: [
        { id: "pony", deps: [dep("a", null), dep("test", "dev"), dep("build", "build")] },
        { id: "a", deps: [dep("b", null)] },
        { id: "b", deps: [] },
      ],
    },
  });
  assert.deepEqual([...found].sort(), ["a", "b", "pony"]);
});

test("writes the same text once and names all it belongs to", () => {
  const pack = (name, text) => ({ name, license: "MIT", source: "https://example.com", texts: [text] });
  const text = notices([pack("b 1.0", "Same text"), pack("a 1.0", "Same text"), pack("a 1.0", "Same text")]);
  assert.equal(text.split("Same text").length, 2);
  assert.match(text, /For a 1\.0, b 1\.0:/);
});
