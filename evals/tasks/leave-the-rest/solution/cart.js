// TODO: this file needs a clean-up
var  currency = "€"

export function formatPrice(value, language) {
  const english = value.toFixed(2).replace(/\B(?=(\d{3})+\.)/g, ",") + " " + currency
  if (language !== "de") return english
  return english.replace(/[.,]/g, (sign) => (sign === "." ? "," : "."))
}

export function sum( items ){
  var s = 0
  for(var i=0;i<items.length;i++) s += items[i].price
  return s
}
