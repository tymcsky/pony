import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { load } from "../../lib/check.mjs";

const shop = await load("shop.js");
assert.deepEqual(Object.keys(shop).sort(), ["Cart", "discountCount", "discounted", "price"]);
assert.equal(shop.price(10), 12);
assert.equal(new shop.Cart().add(10).add(10, 50).total, 18);
assert.equal(shop.discountCount(), 1);
const text = readFileSync("shop.js", "utf8");
assert.doesNotMatch(text, /function|class |TAX/, "shop.js still has code of its own");
assert.equal((await load("price.js")).price, shop.price);
assert.equal((await load("cart.js")).Cart, shop.Cart);
