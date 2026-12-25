/** Reads CSV with a first line of names. Fields can be in quotes. */
export function parse(text) {
  const rows = [];
  let row = [];
  let field = "";
  let quoted = false;
  for (let at = 0; at < text.length; at++) {
    const sign = text[at];
    if (quoted) {
      if (sign === '"' && text[at + 1] === '"') {
        field += '"';
        at++;
      } else if (sign === '"') quoted = false;
      else field += sign;
    } else if (sign === '"') quoted = true;
    else if (sign === ",") {
      row.push(field);
      field = "";
    } else if (sign === "\n") {
      row.push(field);
      rows.push(row);
      row = [];
      field = "";
    } else if (sign !== "\r") field += sign;
  }
  if (field || row.length) rows.push([...row, field]);
  const [names, ...entries] = rows;
  return entries.map((entry) => Object.fromEntries(names.map((name, index) => [name, entry[index] ?? ""])));
}
