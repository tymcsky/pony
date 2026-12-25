// TODO: this file needs a clean-up
var  currency = "€"

export function formatPrice(value, language) {
  return value.toFixed(2).replace(/\B(?=(\d{3})+\.)/g, ",") + " " + currency
}

export function sum( items ){
  var s = 0
  for(var i=0;i<items.length;i++) s += items[i].price
  return s
}
