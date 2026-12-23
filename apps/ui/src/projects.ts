// The user's projects: how sessions belong to them, and what can be done with their files.
import type { Project, ProjectFile, ProjectText, SessionInfo } from "./api";

export type ProjectList = Record<string, Project>;

/** What the user can change about a project. */
export function textOf({ name, cwd, instructions, model, effort, mode, copy }: Project): ProjectText {
  return { name, cwd, instructions, model, effort, mode, copy };
}

/** The project of a session. It is gone if the user deleted it. */
export function projectOf(session: Pick<SessionInfo, "project"> | undefined, list: ProjectList): Project | undefined {
  return session?.project ? list[session.project] : undefined;
}

export interface Group {
  key: string;
  project?: Project;
  sessions: SessionInfo[];
}

/**
 * Sorts sessions, the latest first, into their projects, and adds the empty projects. A session of
 * an older Pony can be in none for a moment, and is under its folder until then.
 */
export function groupByProject(sessions: SessionInfo[], list: ProjectList, empty: Project[]): Group[] {
  const groups = new Map<string, Group>();
  for (const session of sessions) {
    const project = projectOf(session, list) ?? projectIn(session.cwd, list);
    const key = project?.id ?? session.cwd;
    const group = groups.get(key) ?? { key, project, sessions: [] };
    group.sessions.push(session);
    groups.set(key, group);
  }
  for (const project of empty) if (!groups.has(project.id)) groups.set(project.id, { key: project.id, project, sessions: [] });
  // A new project is on top before it has a session.
  const latest = ({ project, sessions }: Group) => sessions[0]?.updated_ms ?? project?.created_ms ?? 0;
  return [...groups.values()].sort((a, b) => latest(b) - latest(a));
}

/** The first sessions of a list, and later ones that must stay in view. A single one is not worth hiding. */
export function latestAnd(sessions: SessionInfo[], max: number, isNeeded: (session: SessionInfo) => boolean): SessionInfo[] {
  const shown = sessions.filter((session, at) => at < max || isNeeded(session));
  return shown.length + 1 >= sessions.length ? sessions : shown;
}

/** Whether an empty project is worth a place in the list: it is new, or the user has put something into it. */
export function isWanted({ id, instructions, files }: Project, sessions: SessionInfo[]): boolean {
  return !!instructions || files.length > 0 || !sessions.some((session) => session.project === id);
}

/** The project of a folder. Between several, it is the first one that was made, as in the terminal. */
export function projectIn(cwd: string, list: ProjectList): Project | undefined {
  return Object.values(list)
    .filter((project) => project.cwd === cwd)
    .sort((a, b) => a.created_ms - b.created_ms)[0];
}

/** The projects, those with the latest session first. */
export function latestProjects(list: ProjectList, sessions: SessionInfo[]): Project[] {
  const latest: Record<string, number> = {};
  for (const { project, updated_ms } of sessions) if (project) latest[project] = Math.max(latest[project] ?? 0, updated_ms);
  const used = ({ id, created_ms }: Project) => Math.max(latest[id] ?? 0, created_ms);
  return Object.values(list).sort((a, b) => used(b) - used(a));
}

const ending = (name: string) => /\.([^.]+)$/.exec(name)?.[1]?.toLowerCase() ?? "";

export const isMarkdown = (name: string) => ["md", "markdown"].includes(ending(name));

/** Whether the desktop app opens such a file. It has the same list. */
export const canOpen = (name: string) =>
  ["html", "htm", "svg", "pdf", "png", "jpg", "jpeg", "gif", "webp", "csv", "md", "txt", "xlsx", "docx", "pptx"].includes(ending(name));

export function fileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} bytes`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/** The files of a project that `@` offers for what was typed after it. */
export function matching(files: ProjectFile[], query: string): ProjectFile[] {
  const wanted = query.toLowerCase();
  return files.filter(({ name }) => name.toLowerCase().includes(wanted));
}
