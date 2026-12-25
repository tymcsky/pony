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

export function round(value) {
  return Math.round(value * 100) / 100;
}
