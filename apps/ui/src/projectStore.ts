// What the user does with their projects.
import type { FileData, Project, ProjectText } from "./api";
import { isPhone } from "./platform";
import { projectIn, textOf } from "./projects";
import { attempt, call, chooseProject, closeSettings, openSession, renewAll, useStore } from "./store";

/** Also after each change, because the terminal and the agent change them too. */
export async function loadProjects() {
  // A computer with an older Pony does not know them.
  const projects = await call("projects/list", {}).catch((): Project[] => []);
  const projectList = Object.fromEntries(projects.map((project) => [project.id, project]));
  const { project, projectPage, folder } = useStore.getState();
  useStore.setState({
    projectList,
    project: project && projectList[project] ? project : ((folder && projectIn(folder, projectList)?.id) ?? null),
    projectPage: projectPage && !["all", "new"].includes(projectPage) && !projectList[projectPage] ? "all" : projectPage,
  });
}

/** Shows all projects, the form for a new one, or one of them, with one of its files. */
export function openProjects(projectPage = "all", projectFile: string | null = null) {
  closeSettings();
  useStore.setState({ projectPage, projectFile, drawer: false });
  // The user may have put files into its folder.
  void loadProjects();
}

export function closeProjects() {
  // On a phone, they were opened from the list.
  useStore.setState({ projectPage: null, projectFile: null, drawer: isPhone });
}

/** Changes a project. Returns whether it worked. */
export async function changeProject(id: string, change: Partial<ProjectText>): Promise<boolean> {
  const project = useStore.getState().projectList[id];
  if (!project) return false;
  const saved = await attempt(() => call("projects/save", { id, project: { ...textOf(project), ...change } }));
  if (saved) showProject(saved);
  // Its folder can be another one now.
  if (saved && useStore.getState().project === id) chooseProject(id);
  return !!saved;
}

export async function makeProject(project: ProjectText): Promise<boolean> {
  const made = await attempt(() => call("projects/save", { project }));
  if (!made) return false;
  showProject(made);
  // It can take the place of the one that Pony made, and then has sessions.
  const { sessions } = useStore.getState();
  renewAll(Object.keys(sessions).filter((id) => sessions[id]?.project === made.id));
  chooseProject(made.id);
  openProjects(made.id);
  return true;
}

function showProject(project: Project) {
  useStore.setState(({ projectList }) => ({ projectList: { ...projectList, [project.id]: project } }));
}

/** Puts sessions into a project. */
export async function moveSessions(ids: string[], project: string) {
  // Those that could be moved are in the list of sessions that follows.
  await attempt(() => call("sessions/move", { session_ids: ids, project }));
  await loadSessions();
  renewAll(ids);
}

async function loadSessions() {
  const sessions = await attempt(() => call("sessions/list", {}));
  if (sessions) useStore.setState({ sessions: Object.fromEntries(sessions.map((session) => [session.session_id, session])) });
}

/** Deletes a project with its files. Its sessions go to the archive. */
export async function deleteProject(id: string) {
  const { active, sessions } = useStore.getState();
  const isOpen = !!active && sessions[active]?.project === id;
  const done = await attempt(async () => {
    await call("projects/delete", { id });
    return true;
  });
  await loadProjects();
  if (!done) return;
  await loadSessions();
  if (isOpen) openSession(null);
  else if (useStore.getState().projectPage === null) openProjects();
}

export async function addProjectFiles(id: string, files: FileData[]) {
  for (const file of files) {
    const project = await attempt(() => call("projects/add_file", { id, file }));
    if (project) showProject(project);
  }
}

export async function deleteProjectFile(id: string, path: string) {
  const project = await attempt(() => call("projects/delete_file", { id, path }));
  if (project) showProject(project);
}
