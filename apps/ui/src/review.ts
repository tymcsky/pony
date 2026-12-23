// The findings of a review, which the user goes through one by one.
import type { FindingMark } from "./api";

export interface Finding {
  /** The call that reported it, and its place in the list of that call. */
  item: string;
  index: number;
  title: string;
  detail: string;
  severity: "high" | "medium" | "low";
  path?: string;
  line?: number;
  /** The text of that line at the time of the review. */
  code?: string;
  mark: FindingMark;
}

export const keyOf = ({ item, index }: Finding) => `${item}:${index}`;

export const isOpen = ({ mark }: Finding) => mark === "open";

const ORDER = ["high", "medium", "low"];

/** A list in the input of a call. Pony also takes one that a model wrote as a text. */
export function listIn(input: any, name: string): any[] {
  const value = input?.[name];
  if (typeof value !== "string") return Array.isArray(value) ? value : [];
  try {
    const list = JSON.parse(value);
    return Array.isArray(list) ? list : [];
  } catch {
    return [];
  }
}

/** Reads the input of a call that succeeded, so Pony has checked it already. */
export function findingsOf(item: string, input: any): Finding[] {
  return listIn(input, "findings").map(({ title, detail, severity, path, line, code }: Finding, index: number) => ({
    item,
    index,
    title: title.trim(),
    detail,
    severity,
    path: path?.trim().replace(/\\/g, "/").replace(/^\.\//, "") || undefined,
    line: line || undefined,
    code: code?.trim() || undefined,
    mark: "open",
  }));
}

/** Puts findings together. Small models report them one at a time, and sometimes repeat some. */
export function joinFindings(known: Finding[], more: Finding[]): Finding[] {
  const place = ({ path, line, title }: Finding) => `${path}:${line}:${title}`;
  const places = new Set(known.map(place));
  return sortFindings([...known, ...more.filter((finding) => !places.has(place(finding)))]);
}

/** The most serious ones first. */
export function sortFindings(findings: Finding[]): Finding[] {
  return findings.toSorted((a, b) => ORDER.indexOf(a.severity) - ORDER.indexOf(b.severity));
}

/** The one to look at after `key`: the next open one, or else the first open one. */
export function nextOpen(findings: Finding[], key: string): Finding | undefined {
  const at = findings.findIndex((finding) => keyOf(finding) === key);
  return findings.slice(at + 1).find(isOpen) ?? findings.slice(0, Math.max(at, 0)).find(isOpen);
}

export function placeText({ path, line }: Finding): string {
  return path ? (line ? `${path}:${line}` : path) : "";
}

/** The message that asks the agent to fix findings. */
export function fixMessage(findings: Finding[]): string {
  const texts = findings.map((finding) => {
    const place = placeText(finding);
    return `${place && `\`${place}\`: `}${finding.title}\n${finding.detail.trim()}`;
  });
  if (texts.length === 1) return `Fix this finding of your review:\n\n${texts[0]}`;
  return `Fix these findings of your review:\n\n${texts.map((text, index) => `${index + 1}. ${text}`).join("\n\n")}`;
}

/** Where a finding is now, from 1. Its line moves when the lines above it change. */
export function currentLine(lines: string[], { line, code }: Pick<Finding, "line" | "code">): number | undefined {
  const plain = (text: string) => text.replace(/\s+/g, " ").trim();
  const wanted = plain(code?.split("\n")[0] ?? "");
  if (!wanted) return line && line <= lines.length ? line : undefined;
  const nearest = (matches: (text: string) => boolean) =>
    lines
      .flatMap((text, index) => (matches(plain(text)) ? [index + 1] : []))
      .sort((a, b) => Math.abs(a - (line ?? 1)) - Math.abs(b - (line ?? 1)))[0];
  return nearest((text) => text === wanted) ?? nearest((text) => text.includes(wanted));
}
