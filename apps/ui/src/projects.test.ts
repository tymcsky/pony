import { expect, test } from "vitest";
import type { Project, SessionInfo } from "./api";
import { canOpen, fileSize, groupByProject, latestAnd, isWanted, latestProjects, projectIn } from "./projects";
import { groupRows, type ToolEntry } from "./session";

const project = (id: string, created_ms: number): Project => ({ id, name: id, cwd: "/work", created_ms, folder: `/pony/${id}`, files: [] });
const session = (session_id: string, updated_ms: number, project?: string) => ({ session_id, cwd: "/work", updated_ms, project }) as SessionInfo;

test("sessions are in their project, and the others in the one of their folder", () => {
  const list = { a: project("a", 1), empty: project("empty", 50) };
  const sessions = [session("3", 30, "a"), session("2", 20), session("1", 10, "deleted"), { ...session("0", 5), cwd: "/other" }];
  const shown = (empty: Project[]) => groupByProject(sessions, list, empty).map(({ key, sessions }) => [key, sessions.map((one) => one.session_id)]);
  expect(shown([])).toEqual([
    ["a", ["3", "2", "1"]],
    ["/other", ["0"]],
  ]);
  expect(shown([list.empty])[0]).toEqual(["empty", []]);
});

test("a project without sessions stays in the list if it is new or has something in it", () => {
  const archived = [session("1", 10, "a")];
  expect(isWanted(project("a", 1), [])).toBe(true);
  expect(isWanted(project("a", 1), archived)).toBe(false);
  expect(isWanted({ ...project("a", 1), instructions: "Be brief." }, archived)).toBe(true);
});

test("the project that was used last is the first", () => {
  const list = { a: project("a", 1), b: project("b", 2), new: project("new", 25) };
  expect(latestProjects(list, [session("1", 30, "a"), session("2", 20, "b")]).map(({ id }) => id)).toEqual(["a", "new", "b"]);
});

test("a long list shows its latest sessions, and those that need the user", () => {
  const sessions = [5, 4, 3, 2, 1].map((at) => session(String(at), at));
  const shown = (max: number, needed: string) => latestAnd(sessions, max, ({ session_id }) => session_id === needed).map((one) => one.session_id);
  expect(shown(2, "1")).toEqual(["5", "4", "1"]);
  // A button that shows one more takes as much room as the session itself.
  expect(shown(4, "")).toHaveLength(5);
  expect(shown(9, "")).toHaveLength(5);
});

test("a folder leads to the first project that it got", () => {
  expect(projectIn("/work", { a: project("a", 1) })?.id).toBe("a");
  expect(projectIn("/work", { a: project("a", 1), b: project("b", 2) })?.id).toBe("a");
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
