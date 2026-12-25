const TAX = 0.2;
let discounts = 0;

export function price(net) {
  return round(net * (1 + TAX));
}

export function discounted(net, percent) {
  discounts++;
  return price(net * (1 - percent / 100));
}

export const discountCount = () => discounts;

function round(value) {
  return Math.round(value * 100) / 100;
}

export class Cart {
  #items = [];

  add(net, percent = 0) {
    this.#items.push(percent ? discounted(net, percent) : price(net));
    return this;
  }

  get total() {
    return round(this.#items.reduce((sum, item) => sum + item, 0));
  }
}
