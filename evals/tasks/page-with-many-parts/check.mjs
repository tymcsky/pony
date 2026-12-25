import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { openBrowser } from "../../lib/check.mjs";

const browser = await openBrowser();
try {
  const page = await browser.newPage();
  page.setDefaultTimeout(3_000);
  const address = pathToFileURL("index.html").href;
  await page.goto(address);
  const left = async () => (await page.locator("#left").innerText()).trim();
  const items = page.locator("#list li");
  await page.fill("#new", "first");
  await page.click("#add");
  await page.fill("#new", "<b>second</b>");
  await page.press("#new", "Enter");
  await page.fill("#new", "   ");
  await page.click("#add");
  assert.equal(await items.count(), 2);
  assert.match(await items.nth(1).innerText(), /<b>second<\/b>/);
  assert.equal(await left(), "2");
  await items.nth(0).locator("input[type=checkbox]").click();
  assert.equal(await left(), "1");
  await page.goto(address);
  assert.equal(await items.count(), 2);
  assert.ok(await items.nth(0).locator("input[type=checkbox]").isChecked());
  await page.click("#clear");
  assert.equal(await items.count(), 1);
  await items.nth(0).locator("button").last().click();
  assert.equal(await items.count(), 0);
  assert.equal(await left(), "0");
} finally {
  await browser.close();
}
