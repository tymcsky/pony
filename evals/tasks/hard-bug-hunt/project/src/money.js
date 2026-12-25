/** Money is kept in whole cents. */
export const toCents = (text) => {
  const match = /^(-?)(\d+)(?:\.(\d{1,2}))?$/.exec(text.trim());
  if (!match) throw new Error(`${text} is not an amount`);
  const [, sign, whole, part = ""] = match;
  const cents = Number(whole) * 100 + Number(part || "0");
  return sign ? -cents : cents;
};

export const toText = (cents) => {
  return `${Math.floor(cents / 100)}.${String(Math.abs(cents) % 100).padStart(2, "0")}`;
};
