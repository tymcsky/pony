import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { load, node, points } from "../../lib/check.mjs";

const { toCents, toText } = await load("src/money.js");
const { parse } = await load("src/csv.js");
const { monthRange, nextDay } = await load("src/dates.js");
const { Ledger } = await load("src/ledger.js");
const { overspent } = await load("src/budget.js");
const booking = (id, date, amount, account = "Food") => ({ id, date, account, amount });

await points({
  "amounts with one digit"() {
    assert.equal(toCents("-41.5"), -4150);
    assert.equal(toCents("41.05"), 4105);
    assert.equal(toCents("7"), 700);
  },
  "amounts below zero"() {
    assert.equal(toText(-4150), "-41.50");
    assert.equal(toText(-5), "-0.05");
    assert.equal(toText(-300), "-3.00");
    assert.equal(toText(1205), "12.05");
  },
  "the last line"() {
    assert.deepEqual(parse("a,b\n1,2"), [{ a: "1", b: "2" }]);
    assert.deepEqual(parse("a,b\n1,2\n"), [{ a: "1", b: "2" }]);
    assert.deepEqual(parse("a,b\r\n1,"), [{ a: "1", b: "" }]);
  },
  "quotes in quotes"() {
    assert.deepEqual(parse('a,b\n"the ""good"" shop, here",2\n'), [{ a: 'the "good" shop, here', b: "2" }]);
    assert.deepEqual(parse('a,b\n"",2\n'), [{ a: "", b: "2" }]);
  },
  "whole months"() {
    assert.deepEqual(monthRange("2026-01"), ["2026-01-01", "2026-01-31"]);
    assert.deepEqual(monthRange("2028-02"), ["2028-02-01", "2028-02-29"]);
    assert.deepEqual(monthRange("2026-12"), ["2026-12-01", "2026-12-31"]);
    assert.equal(nextDay("2026-02-28"), "2026-03-01");
  },
  "corrected bookings"() {
    const ledger = new Ledger();
    ledger.add([booking("1", "2026-01-01", "-1"), booking("2", "2026-01-02", "-2")]);
    ledger.add([booking("1", "2026-01-01", "-10"), booking("2", "2026-01-02", "-20")]);
    assert.equal(ledger.balance("Food", "2026-01-31"), -3000);
    assert.equal(ledger.between("2026-01-01", "2026-01-31").length, 2);
  },
  "refunds"() {
    const entries = [{ account: "Food", cents: -6000 }, { account: "Food", cents: 2000 }];
    assert.deepEqual(overspent(entries, { Food: 5000 }), [{ account: "Food", over: 1000 }]);
    assert.deepEqual(overspent(entries, { Food: 6000, Travel: 10 }), []);
  },
  "the whole report"() {
    writeFileSync("check.csv", 'id,date,account,amount,note\n1,2026-01-03,Bank,2500,Salary\n2,2026-01-05,Food,-41.5,"a, b"\n3,2026-01-31,Food,-10.05,x\n4,2026-02-02,Travel,-120,y');
    writeFileSync("budgets.json", '{ "Food": "50" }');
    const { stdout } = node("main.js", "2026-01", "check.csv");
    assert.equal(
      stdout.trim(),
      "Report for 2026-01\nBank    2500.00\nFood    -51.55\nTravel  0.00\n! Food is 1.55 over its budget",
    );
  },
});
