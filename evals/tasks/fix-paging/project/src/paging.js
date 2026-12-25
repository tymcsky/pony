/** Splits items into pages. */
export function pages(items, size) {
  const count = Math.floor(items.length / size);
  return Array.from({ length: count }, (_, index) => page(items, index, size));
}

export function page(items, index, size) {
  return items.slice(index * size, (index + 1) * size);
}
