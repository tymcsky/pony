import { expect, test } from "vitest";
import type { Project, SessionInfo } from "./api";
import { canOpen, fileSize, groupByProject, latestAnd, looseSessions, projectIn } from "./projects";
import { groupRows, type ToolEntry } from "./session";

const project = (id: string, created_ms: number): Project => ({ id, name: id, cwd: "/work", created_ms, folder: `/pony/${id}`, files: [] });
const session = (session_id: string, updated_ms: number, project?: string) => ({ session_id, cwd: "/work", updated_ms, project }) as SessionInfo;

test("sessions are in their project, and the others in their folder", () => {
  const list = { a: project("a", 1), empty: project("empty", 50) };
  const sessions = [session("3", 30, "a"), session("2", 20), session("1", 10, "deleted")];
  const shown = (withEmpty: boolean) => groupByProject(sessions, list, withEmpty).map(({ key, sessions }) => [key, sessions.map((one) => one.session_id)]);
  expect(shown(false)).toEqual([
    ["a", ["3"]],
    ["/work", ["2", "1"]],
  ]);
  expect(shown(true)[0]).toEqual(["empty", []]);
  expect(looseSessions(sessions, "/work", list).map((one) => one.session_id)).toEqual(["2", "1"]);
  expect(looseSessions(sessions, "/other", list)).toEqual([]);
});

test("a long list shows its latest sessions, and those that need the user", () => {
  const sessions = [5, 4, 3, 2, 1].map((at) => session(String(at), at));
  const shown = (max: number, needed: string) => latestAnd(sessions, max, ({ session_id }) => session_id === needed).map((one) => one.session_id);
  expect(shown(2, "1")).toEqual(["5", "4", "1"]);
  // A button that shows one more takes as much room as the session itself.
  expect(shown(4, "")).toHaveLength(5);
  expect(shown(9, "")).toHaveLength(5);
});

test("a folder leads to its project, unless it has several", () => {
  expect(projectIn("/work", { a: project("a", 1) })?.id).toBe("a");
  expect(projectIn("/work", { a: project("a", 1), b: project("b", 2) })).toBeUndefined();
  expect(projectIn("/other", { a: project("a", 1) })).toBeUndefined();
});

test("a saved artifact stands on its own in the chat", () => {
  const call = (id: string, status: ToolEntry["status"]) => ({ kind: "tool", id, tool: "save_artifact", title: "Save plan.md", status, output: "" }) as ToolEntry;
  expect(groupRows([call("1", "succeeded")])[0]!.kind).toBe("tool");
  expect(groupRows([call("1", "failed")])[0]!.kind).toBe("work");
});

test("only files that show something can be opened", () => {
  expect(canOpen("Report.HTML") && canOpen("plan.md")).toBe(true);
  expect(canOpen("run.bat") || canOpen("html") || canOpen("plan.md.exe")).toBe(false);
  expect(fileSize(300)).toBe("300 bytes");
  expect(fileSize(2_500_000)).toBe("2.4 MB");
});
