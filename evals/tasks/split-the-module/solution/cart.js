import { discounted, price, round } from "./price.js";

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
