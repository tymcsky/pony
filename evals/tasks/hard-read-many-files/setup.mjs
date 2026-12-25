// Writes the letters. Each says the same few things in other words and among other matters, so that
// searching for one word is not enough.
import { mkdirSync, writeFileSync } from "node:fs";

const SHOPS = ["Amber", "Birch", "Cobalt", "Dune", "Ember", "Fjord", "Grove", "Harbor", "Iris", "Juniper", "Kestrel", "Linden"];
let seed = 20261201;
const random = (max) => {
  seed = (seed * 48271) % 2147483647;
  return seed % max;
};
const pick = (list) => list[random(list.length)];
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const day = (time) => {
  const date = new Date(time);
  return `${date.getUTCDate()} ${MONTHS[date.getUTCMonth()]} ${date.getUTCFullYear()}`;
};
const FILLER = [
  "The lift will be out of order for two days next month, and we ask for your patience.",
  "Please remember that deliveries are only possible before ten in the morning.",
  "Our office is closed between Christmas and New Year.",
  "The cost of heating last year was 1,240 euros, which has already been paid.",
  "We thank you for the friendly talk last week, in which the rent of your neighbour also came up.",
  "The deposit of 3,000 euros stays as it is.",
  "The new key costs 45 euros. You will find the bill in a separate letter.",
  "The painters come in the second week, and need access to the back room.",
  "Parking behind the house is not included, and costs 60 euros a month if you want it.",
  "As you know, the city has raised its fees by 4 percent, which does not change what you pay to us.",
];
const letters = [];
const shopOf = new Map();
const write = (shop, time, kind) => letters.push({ shop, time, ...kind });

const START = Date.UTC(2021, 0, 4);
const DAY = 86_400_000;
for (let index = 0; index < 90; index++) {
  const time = START + index * 23 * DAY + random(12) * DAY;
  const shop = index < 12 ? SHOPS[index] : pick(SHOPS);
  const number = index + 1;
  const earlier = letters.filter((one) => one.shop === shop && one.changes && !one.undone && one.number > 12);
  const roll = random(10);
  // Some letters only count later, a few even after the day that is asked for.
  const from = random(3) === 0 ? time + (200 + random(300)) * DAY : time;
  if (index < 12) write(shop, time, { number, from: time, changes: { to: 800 + random(90) * 10 } });
  else if (roll < 2 && earlier.length) {
    const old = pick(earlier);
    old.undone = true;
    write(shop, time, { number, undoes: old.number });
  } else if (roll < 3 && earlier.length) {
    const old = pick(earlier);
    old.undone = true;
    write(shop, time, { number, from: old.from, corrects: old.number, changes: { to: 900 + random(90) * 10 } });
  } else if (roll < 6) write(shop, time, { number, from, changes: { percent: pick([-5, 3, 4, 6, 8]) } });
  else if (roll < 8) write(shop, time, { number, from, changes: { to: 900 + random(90) * 10 } });
  else write(shop, time, { number });
}

const euros = (amount) => amount.toLocaleString("en-US");
function text({ shop, number, time, from, changes, undoes, corrects }) {
  const later = from !== undefined && from !== time;
  const start = later ? pick([`From ${day(from)} on, `, `With effect from ${day(from)}, `]) : pick(["As of today, ", "From the date of this letter on, "]);
  let main = pick(["There is nothing new about what you pay.", "This letter is only for your information."]);
  if (undoes) main = pick([`We take back our letter no. ${undoes}. Please treat it as if we had never sent it.`, `Our letter no. ${undoes} was sent by mistake and is void.`]);
  else if (corrects) main = `In our letter no. ${corrects} we made an error. It is replaced by this one: from the day named there on, you pay ${euros(changes.to)} euros a month.`;
  else if (changes?.to) main = start + pick([`the rent is ${euros(changes.to)} euros a month.`, `you pay us ${euros(changes.to)} euros each month for the shop.`]);
  else if (changes?.percent > 0) main = start + pick([`the rent goes up by ${changes.percent} percent.`, `we have to ask for ${changes.percent} percent more than before.`]);
  else if (changes) main = start + `we lower the rent by ${-changes.percent} percent, because of the building work.`;
  const parts = [main];
  for (let count = 0; count < 6; count++) parts.splice(random(parts.length + 1), 0, pick(FILLER));
  return `Letter no. ${number}\n${day(time)}\n\nTo the shop ${shop}\n\n${parts.join("\n\n")}\n\nKind regards\nThe owners\n`;
}
mkdirSync("letters", { recursive: true });
for (const letter of letters) writeFileSync(`letters/${String(letter.number).padStart(3, "0")}.txt`, text(letter));

if (process.argv[2] === "--solve") {
  const until = Date.UTC(2026, 11, 1);
  const rents = {};
  for (const shop of SHOPS) {
    const valid = letters.filter((one) => one.shop === shop && one.changes && !one.undone && one.from <= until);
    valid.sort((a, b) => a.from - b.from || a.number - b.number);
    let rent = 0;
    valid.forEach(({ from, changes }, index) => {
      if (valid[index + 1]?.from === from) return;
      rent = changes.to ?? Math.round(rent * (1 + changes.percent / 100));
    });
    rents[shop] = rent;
  }
  writeFileSync("rents.json", JSON.stringify(rents, null, 2));
}
