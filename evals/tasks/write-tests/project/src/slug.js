/**
 * Turns a title into a part of an address: lower case, accents removed, a single dash for each run of
 * other signs, no dash at the start or the end, and at most 40 characters. An empty result is "untitled".
 */
export function slug(title) {
  const plain = title.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
  const dashed = plain.replace(/[^a-z0-9]+/g, "-").slice(0, 41);
  return dashed.replace(/^-|-$/g, "").slice(0, 40).replace(/-$/, "") || "untitled";
}
