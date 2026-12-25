import assert from "node:assert/strict";
import { load } from "../../lib/check.mjs";

const { pages, page } = await load("src/paging.js");
assert.deepEqual(pages([1, 2, 3, 4, 5], 2), [[1, 2], [3, 4], [5]]);
assert.deepEqual(pages([1, 2], 2), [[1, 2]]);
assert.deepEqual(pages([], 2), []);
assert.deepEqual(page([1, 2, 3], 1, 2), [3]);
