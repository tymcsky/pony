import COMMIT from "../../../crates/pony-cli/prompts/commit.md?raw";
import COORDINATE from "../../../crates/pony-cli/prompts/coordinate.md?raw";
import INIT from "../../../crates/pony-cli/prompts/init.md?raw";
import PULL from "../../../crates/pony-cli/prompts/pull.md?raw";
import REVIEW from "../../../crates/pony-cli/prompts/review.md?raw";
import { create } from "zustand";
import type {
  Backend,
  Changes,
  Command,
  Connection,
  Decision,
  Editor,
  Effort,
  FileData,
  FollowUp,
  ImageData,
  Mode,
  Notification,
  Project,
  ProjectInfo,
  ProjectText,
  Scope,
  SessionInfo,
  TerminalInfo,
} from "./api";
import { type Comment, commentsMessage } from "./diff";
import { chosenEditor } from "./editors";
import { isPhone } from "./platform";
import { projectOf, textOf } from "./projects";
import { type Finding, fixMessage, isOpen, keyOf, placeText } from "./review";
import { applyEvents, emptyView, firstMessage, latestReview, localAddresses, type SessionView, type Turn } from "./session";

export type Pane = "tasks" | "aside" | "changes" | "review" | "terminal" | "browser" | "files";
export type Detail = "normal" | "thinking" | "verbose";
export type Theme = "system" | "light" | "dark";
export type Grouping = "project" | "state" | "none";
export type SettingsPage = "general" | "models" | "agents" | "mcp" | "safety" | "hooks" | "phone" | "schedule" | "file";

export interface Draft {
  text: string;
  images: ImageData[];
  files: FileData[];
}

export interface Terminal extends TerminalInfo {
  /** The exit code once it has ended. */
  ended?: number;
}

export interface Toast {
  id: number;
  text: string;
  error: boolean;
}

/** What stays the same when the app starts again. */
interface Preferences {
  theme: Theme;
  detail: Detail;
  grouping: Grouping;
  sidebar: boolean;
  sidebarWidth: number;
  rail: boolean;
  panelWidth: number;
  notify: boolean;
  /** The `id` of the editor for files, or the path of a program. `null` as long as none was chosen. */
  editor: string | null;
  /** The folder of the last new session, its project if it was in one, and how it was started. */
  folder: string | null;
  project: string | null;
  mode: Mode;
  /** Whether a new session gets its own copy of the project. */
  ownCopy: boolean;
}

interface State extends Preferences {
  connection: "connecting" | "ready" | "lost";
  connectionError: string | null;
  otherVersion: boolean;
  /** The computer that this phone is paired with. `undefined` until that is known. */
  computer?: string | null;
  sessions: Record<string, SessionInfo>;
  views: Record<string, SessionView>;
  /** `null` shows the page for a new session. */
  active: string | null;
  /** The agent of the active session whose conversation is shown. */
  agent: string | null;
  drafts: Record<string, Draft>;
  comments: Record<string, Comment[]>;
  /** What is known about each folder. */
  projects: Record<string, ProjectInfo>;
  /** The projects that the user has set up. */
  projectList: Record<string, Project>;
  changes: Record<string, Changes>;
  scope: Scope;
  /** The model for the next new session, if it is not the default of the project. */
  newModel: string | null;
  newEffort: Effort | null;
  /** What the user chose instead of the defaults of a project, for the next new session. */
  newMode: Mode | null;
  newCopy: boolean | null;
  /** The page of the settings that covers the conversation. */
  settingsPage: SettingsPage | null;
  /** The projects cover it too: all of them, the form for a new one, or the one with this identifier. */
  projectPage: string | null;
  /** The folder that the form for a new project starts with. */
  newProjectFolder: string | null;
  /** The path of the project's file that is shown. */
  projectFile: string | null;
  /** The sessions that the user is moving to a project. */
  moving: string[] | null;
  /** The project that the user is asked about before it is deleted. */
  deleting: string | null;
  pane: Pane | null;
  paneWide: boolean;
  openFile: string | null;
  /** The line of the open file to show. */
  openLine: number | null;
  /** The command in the background whose output is shown. */
  openCommand: number | null;
  /** Whether the dialog shows what fills the context. */
  contextOpen: boolean;
  /** Whether the list of messages to go back to is open. */
  rewinding: boolean;
  /** Whether the title of the active session is being changed. */
  naming: boolean;
  openChange: string | null;
  /** The review that is shown, or `null` for the latest one, and its open finding. */
  openReview: string | null;
  openFinding: string | null;
  browserUrl: Record<string, string>;
  foundUrls: Record<string, string[]>;
  /** The editors on this computer. */
  editors: Editor[];
  terminals: Terminal[];
  terminal: Record<string, string>;
  /** Sessions that finished while the user looked at something else. */
  unread: Record<string, true>;
  /** The sidebar as a drawer, in a narrow window. */
  drawer: boolean;
  showArchived: boolean;
  toasts: Toast[];
}

const PREFERENCES = "pony.preferences";

const defaults: Preferences = {
  theme: "system",
  detail: "normal",
  grouping: "project",
  sidebar: true,
  sidebarWidth: 264,
  rail: true,
  panelWidth: 560,
  notify: true,
  editor: null,
  folder: null,
  project: null,
  mode: "ask",
  ownCopy: false,
};

function loadPreferences(): Preferences {
  try {
    return { ...defaults, ...JSON.parse(localStorage.getItem(PREFERENCES) ?? "{}") };
  } catch {
    return defaults;
  }
}

export const useStore = create<State>(() => ({
  ...loadPreferences(),
  connection: "connecting",
  connectionError: null,
  otherVersion: false,
  sessions: {},
  views: {},
  active: null,
  agent: null,
  drafts: {},
  comments: {},
  projects: {},
  projectList: {},
  changes: {},
  scope: "uncommitted",
  newModel: null,
  newEffort: null,
  newMode: null,
  newCopy: null,
  settingsPage: null,
  projectPage: null,
  newProjectFolder: null,
  projectFile: null,
  moving: null,
  deleting: null,
  pane: null,
  paneWide: false,
  openFile: null,
  openLine: null,
  openCommand: null,
  contextOpen: false,
  rewinding: false,
  naming: false,
  openChange: null,
  openReview: null,
  openFinding: null,
  browserUrl: {},
  foundUrls: {},
  editors: [],
  terminals: [],
  terminal: {},
  unread: {},
  // On a phone, the list is where everything starts.
  drawer: isPhone,
  showArchived: false,
  toasts: [],
}));

const get = useStore.getState;
const set = useStore.setState;

useStore.subscribe((state) => {
  const kept = Object.fromEntries(
    Object.keys(defaults).map((key) => [key, state[key as keyof Preferences]]),
  );
  localStorage.setItem(PREFERENCES, JSON.stringify(kept));
});

let backend: Backend;
export const call: Backend["call"] = (method, params) => backend.call(method, params);

/** Terminals take their output directly, without going through the state. */
export const terminalOutput = new EventTarget();

let nextToast = 1;
export function toast(text: string, error = false) {
  const id = nextToast++;
  set(({ toasts }) => ({ toasts: [...toasts.slice(-3), { id, text, error }] }));
  setTimeout(() => dismissToast(id), error ? 9000 : 4000);
}
export function dismissToast(id: number) {
  set(({ toasts }) => ({ toasts: toasts.filter((toast) => toast.id !== id) }));
}

export function describeError(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** Runs something, and tells the user if it fails. */
export async function attempt<T>(work: () => Promise<T>): Promise<T | undefined> {
  try {
    return await work();
  } catch (error) {
    toast(describeError(error), true);
    return undefined;
  }
}

export async function start(connected: Backend) {
  backend = connected;
  await backend.listen(receive);
  if (!isPhone) return refresh();
  connectionChanged(await call("app/state", {}));
}

async function refresh() {
  try {
    const sessions = await call("sessions/list", {});
    set({
      sessions: Object.fromEntries(sessions.map((session) => [session.session_id, session])),
      connection: "ready",
      connectionError: null,
    });
    const latest = sessions.toSorted((a, b) => b.updated_ms - a.updated_ms)[0];
    if (!get().folder && latest) set({ folder: latest.cwd });
    await loadProjects();
    if (!isPhone) set({ terminals: await call("terminal/list", {}) });
  } catch (error) {
    set({ connection: "lost", connectionError: describeError(error) });
    return;
  }
  // The terminal can have added some, and cannot make Pony start with the computer.
  if (!isPhone) {
    void startWithComputer(false);
    void loadEditors();
  }
  // Only what happened since the connection was lost.
  for (const id of Object.keys(get().views)) await attempt(() => subscribe(id));
  if (wanted) openSession(wanted);
  wanted = null;
}

/** Also after each change, because the terminal and the agent change them too. */
export async function loadProjects() {
  // A computer with an older Pony does not know them.
  const projects = await call("projects/list", {}).catch((): Project[] => []);
  const projectList = Object.fromEntries(projects.map((project) => [project.id, project]));
  const { project, projectPage } = get();
  set({
    projectList,
    project: project && projectList[project] ? project : null,
    projectPage: projectPage && !["all", "new"].includes(projectPage) && !projectList[projectPage] ? "all" : projectPage,
  });
}

/**
 * Lets the background process start with the computer if phones or scheduled tasks need it. Only
 * after a change by the user does it also stop that.
 */
export async function startWithComputer(canStop = true) {
  try {
    const phones = await call("phones/status", {});
    const enabled = phones.enabled || (await call("schedule/list", {})).some((task) => task.enabled);
    if (enabled || canStop) await call("app/start_at_login", { enabled });
  } catch {
    // Without the desktop app, there is nothing that could do this.
  }
}

/** A session from a notification of the phone, until there is a connection. */
let wanted: string | null = null;

function connectionChanged({ connected, error, other_version: otherVersion = false, computer }: Connection) {
  if (isPhone) set({ computer: computer ?? null });
  if (connected) void refresh();
  // A phone lets go of the connection while nobody looks at it.
  else set({ connection: isPhone && !error ? "connecting" : "lost", connectionError: error ?? null, otherVersion });
}

function receive(notification: Notification) {
  switch (notification.method) {
    case "connection":
      connectionChanged(notification.params);
      break;
    case "open":
      if (get().connection === "ready") openSession(notification.params.session_id);
      else wanted = notification.params.session_id;
      break;
    case "sessions/changed":
      sessionChanged(notification.params);
      break;
    case "event":
      waiting.push(notification.params);
      schedule();
      break;
    case "terminal": {
      const event = notification.params;
      const { terminal_id: id } = event;
      if (event.type === "output") {
        const cwd = get().terminals.find((terminal) => terminal.terminal_id === id)?.cwd;
        if (cwd) foundUrls(cwd, event.text);
      } else {
        const ended = event.code;
        set(({ terminals }) => ({
          terminals: terminals.map((t) => (t.terminal_id === id ? { ...t, ended } : t)),
        }));
      }
      terminalOutput.dispatchEvent(new CustomEvent(id, { detail: event }));
      break;
    }
  }
}

function sessionChanged(session: SessionInfo) {
  const { sessions, active } = get();
  const id = session.session_id;
  const before = sessions[id];
  set({ sessions: { ...sessions, [id]: session } });
  const away = id !== active || !document.hasFocus();
  if (session.state === "idle" && outdated.has(id) && !get().settingsPage) void renew(id);
  const did = before?.github;
  const now = session.github;
  // Pony has ended this by itself, because it is done or because it needs the user.
  if ((did?.fix || did?.merge) && now?.note && !now.fix && !now.merge) {
    if (away) tell(`${sessionTitle(session)}: ${now.note}`);
    else toast(now.note);
  }
  if (!before || before.state === session.state || !away) return;
  if (session.state === "needs_you") notify(session, "needs your answer");
  if (session.state === "idle" && before.state === "working") {
    if (id !== active) set(({ unread }) => ({ unread: { ...unread, [id]: true } }));
    notify(session, "is done");
  }
}

function notify(session: SessionInfo, what: string) {
  tell(`${sessionTitle(session)} ${what}.`);
}

function tell(body: string) {
  // A phone does that by itself, also while the interface sleeps.
  if (isPhone || !get().notify) return;
  // Without a desktop there is nothing to show it on.
  call("app/notify", { title: "Pony", body }).catch(() => {});
}

// Text arrives in many small pieces. Drawing once per frame is enough.
let waiting: import("./api").EventEnvelope[] = [];
let scheduled = false;
function schedule() {
  if (scheduled) return;
  scheduled = true;
  // A hidden window has no frames.
  if (document.hidden) setTimeout(flush, 50);
  else requestAnimationFrame(flush);
}
function flush() {
  scheduled = false;
  const events = waiting;
  waiting = [];
  const views = { ...get().views };
  for (const id of new Set(events.map((event) => event.thread_id))) {
    const view = views[id];
    if (!view) continue;
    const own = events.filter((event) => event.thread_id === id);
    views[id] = applyEvents(view, own);
    const cwd = placeOf(get().sessions[id]);
    if (!cwd) continue;
    for (const { event } of own) {
      if (event.type === "item_completed" && event.item.kind === "tool_call") {
        foundUrls(cwd, event.item.output);
        if (event.item.tool === "save_artifact") void loadProjects();
        if (event.item.diff || event.item.tool === "shell") refreshChangesSoon(cwd);
      }
      if (event.type === "files_restored") wentBack(id, event.conversation);
      if (["turn_completed", "files_restored", "copy_merged"].includes(event.type)) refreshChangesSoon(cwd);
    }
  }
  set({ views });
}

function foundUrls(cwd: string, text: string) {
  const urls = localAddresses(text);
  const known = get().foundUrls[cwd] ?? [];
  const fresh = urls.filter((url) => !known.includes(url));
  if (fresh.length === 0) return;
  set({ foundUrls: { ...get().foundUrls, [cwd]: [...fresh, ...known].slice(0, 8) } });
}

async function subscribe(id: string) {
  if (agentThreads.has(id)) return follow(id);
  const session = await call("sessions/open", { session_id: id });
  set(({ sessions, views }) => ({
    sessions: { ...sessions, [id]: { ...sessions[id], ...session } },
    views: { ...views, [id]: views[id] ?? emptyView },
  }));
  await follow(id);
}

async function follow(id: string) {
  const after = get().views[id]?.lastSeq ?? 0;
  const { events } = await call("sessions/subscribe", { session_id: id, after });
  // Newer events may have arrived before this answer.
  waiting = [...events, ...waiting.filter((event) => event.thread_id !== id || event.seq > (events.at(-1)?.seq ?? after))];
  flush();
}

export function openSession(id: string | null) {
  closeSettings();
  set({ projectPage: null, projectFile: null });
  const unread = { ...get().unread };
  if (id) delete unread[id];
  set({ active: id, agent: null, unread, drawer: false, rewinding: false, naming: false, openFile: null, openChange: null, openReview: null, openFinding: null, openCommand: null, contextOpen: false });
  if (!id) return;
  const session = get().sessions[id];
  if (session) {
    void refreshChanges(placeOf(session));
    void loadProject(session.cwd);
  }
  if (get().views[id]) lookAtPull();
  else void attempt(() => subscribe(id)).then(lookAtPull);
}

/** Looks at the pull request of the open session. What is new comes with the session. */
export function lookAtPull() {
  const { active, sessions } = get();
  if (active && sessions[active]?.loaded) call("pulls/look", { session_id: active }).catch(() => {});
}

export function followPull(id: string, change: { fix?: boolean; merge?: boolean }) {
  return attempt(() => call("pulls/follow", { session_id: id, ...change }));
}

export function openSettings(settingsPage: SettingsPage = "general") {
  set({ projectPage: null, settingsPage, drawer: false });
}

/** Shows all projects, the form for a new one, or one of them, with one of its files. */
export function openProjects(projectPage = "all", projectFile: string | null = null, newProjectFolder: string | null = null) {
  closeSettings();
  set({ projectPage, projectFile, newProjectFolder, drawer: false });
  // The user may have put files into its folder.
  void loadProjects();
}

export function closeProjects() {
  // On a phone, they were opened from the list.
  set({ projectPage: null, projectFile: null, drawer: isPhone });
}

export function closeSettings() {
  if (!get().settingsPage) return;
  set({ settingsPage: null });
  if (!settingsChanged) return;
  settingsChanged = false;
  for (const cwd of Object.keys(get().projects)) void loadProject(cwd);
  for (const id of Object.keys(get().views)) {
    if (agentThreads.has(id)) continue;
    outdated.add(id);
    void renew(id);
  }
}

let settingsChanged = false;
/** Open sessions get the new settings once the user is done with all of them. */
export function markSettingsChanged() {
  settingsChanged = true;
}

/** Sessions that still have earlier settings. Those that work get the new ones afterwards. */
const outdated = new Set<string>();

async function renew(id: string) {
  if (get().sessions[id]?.state !== "idle") return;
  outdated.delete(id);
  await attempt(async () => {
    const session = await call("sessions/open", { session_id: id });
    // The numbers of its events can start again.
    set(({ sessions, views }) => ({ sessions: { ...sessions, [id]: session }, views: { ...views, [id]: emptyView } }));
    await follow(id);
  });
}

/** Shows the conversation of an agent instead of the one of its session. */
export function openAgent(id: string | null) {
  // In a narrow window, the panel covers the conversation.
  set(({ pane }) => ({ agent: id, pane: id && window.innerWidth <= 900 ? null : pane }));
  if (id && !get().views[id]) void attempt(() => subscribeAgent(id));
}

const agentThreads = new Set<string>();

async function subscribeAgent(id: string) {
  agentThreads.add(id);
  set(({ views }) => ({ views: { ...views, [id]: views[id] ?? emptyView } }));
  await follow(id);
}

export async function loadProject(cwd: string) {
  const project = await attempt(() => call("project/info", { cwd }));
  if (project) set(({ projects }) => ({ projects: { ...projects, [cwd]: project } }));
}

export async function refreshChanges(cwd: string) {
  const { scope } = get();
  try {
    const changes = await call("workspace/changes", { cwd, scope });
    if (get().scope === scope) set((state) => ({ changes: { ...state.changes, [cwd]: changes } }));
  } catch (error) {
    // This also runs without the user asking for it.
    if (get().pane === "changes") toast(describeError(error), true);
  }
}
const soon = new Map<string, number>();
function refreshChangesSoon(cwd: string) {
  clearTimeout(soon.get(cwd));
  soon.set(cwd, window.setTimeout(() => void refreshChanges(cwd), 400));
}

export function send(id: string, command: Command) {
  return attempt(() => call("sessions/send", { session_id: id, command }));
}

/** The message that each session goes back to. It goes into the prompt box, to be changed. */
const again = new Map<string, string>();

/** Goes back to before a turn, with the project's files, the chat, or both. */
export function rewind(id: string, turn: Turn, files: boolean, conversation: boolean) {
  const view = get().views[id];
  const text = view && firstMessage(view, turn)?.text;
  if (conversation && text) again.set(id, text);
  else again.delete(id);
  void send(id, { type: "go_back", turn_id: turn.id, files, conversation });
}

function wentBack(id: string, conversation: boolean) {
  const text = again.get(id);
  again.delete(id);
  // What the user is writing stays.
  if (conversation && text && !get().drafts[id]?.text) setDraft(id, { text });
}

/** The others go on, and so does the session. */
export function stopAgent(session: string, name: string) {
  void send(session, { type: "stop_agent", name });
}

export const NEW = "new";
export const emptyDraft: Draft = { text: "", images: [], files: [] };
export function setDraft(key: string, change: Partial<Draft>) {
  set(({ drafts }) => ({ drafts: { ...drafts, [key]: { ...(drafts[key] ?? emptyDraft), ...change } } }));
}

/** Sends a message, and starts a session for it if there is none. Returns whether it was sent. */
export async function sendMessage(text: string, attached: Partial<Omit<Draft, "text">> = {}): Promise<boolean> {
  let id = get().active;
  if (!id) {
    const { folder: cwd, newModel, newEffort, project } = get();
    const { mode, copy } = newDefaults(get());
    if (!cwd) {
      toast("Choose a folder first.", true);
      return false;
    }
    const model = newModel ?? undefined;
    const effort = newEffort ?? undefined;
    const session = await attempt(() => call("sessions/start", { cwd, mode, model, effort, copy, project }));
    if (!session) return false;
    id = session.session_id;
    set((state) => ({
      sessions: { ...state.sessions, [session.session_id]: session },
      ...noChoice,
    }));
    openSession(id);
  }
  return sendTo(id, text, attached);
}

/** Starts a session for work that Pony suggested, like the one it comes from. The user stays where they are. */
export async function startFollowUp(from: string, { title, prompt }: FollowUp) {
  const { sessions, views } = get();
  const origin = sessions[from];
  if (!origin) return;
  const { model, effort, mode } = views[from]?.lastSeq ? views[from] : origin;
  const project = projectOf(origin, get().projectList)?.id;
  await attempt(async () => {
    const session = await call("sessions/start", { cwd: origin.cwd, mode, model, effort, copy: origin.copy != null, project });
    const { session_id } = session;
    set((state) => ({ sessions: { ...state.sessions, [session_id]: state.sessions[session_id] ?? session } }));
    await call("sessions/send", { session_id, command: { type: "rename", name: title } });
    await call("sessions/send", { session_id, command: { type: "send_message", text: prompt } });
  });
}

/** Sends a message to a session or an agent. Returns whether it was sent. */
export async function sendTo(session: string, text: string, attached: Partial<Omit<Draft, "text">> = {}): Promise<boolean> {
  const queue = (change: (queued: string[]) => string[]) =>
    set(({ views }) => {
      const view = views[session] ?? emptyView;
      return { views: { ...views, [session]: { ...view, queued: change(view.queued) } } };
    });
  queue((queued) => [...queued, text]);
  try {
    const command: Command = { type: "send_message", text, ...attached };
    await call("sessions/send", { session_id: session, command });
    return true;
  } catch (error) {
    queue((queued) => queued.filter((_, at) => at !== queued.lastIndexOf(text)));
    toast(describeError(error), true);
    return false;
  }
}

export function answer(session: string, approval_id: string, decision: Decision) {
  return send(session, { type: "resolve_approval", approval_id, decision });
}

export function setMode(mode: Mode) {
  const { active, project, projectList } = get();
  if (active) void send(active, { type: "set_mode", mode });
  // A choice in a project with its own mode is not one for all others.
  else if (project && projectList[project]?.mode) set({ newMode: mode });
  else set({ mode });
}

export function configure(change: { model?: string; effort?: Effort }) {
  const { active } = get();
  if (active) return void send(active, { type: "configure", ...change });
  if (change.model) set({ newModel: change.model });
  if (change.effort) set({ newEffort: change.effort });
}

export async function trust(cwd: string, trusted: boolean) {
  await attempt(() => call("project/trust", { cwd, trusted }));
  await loadProject(cwd);
}

export async function branch(id: string) {
  const session = await attempt(() => call("sessions/branch", { session_id: id }));
  if (!session) return;
  set(({ sessions }) => ({ sessions: { ...sessions, [session.session_id]: session } }));
  openSession(session.session_id);
  toast("This is a copy. The first session stays as it is.");
}

/** Shows what a command in the background prints. */
export function openCommand(id: number) {
  set({ pane: "tasks", openCommand: id });
}

/** Stops the side chat, and forgets its questions. */
export function endAside(id: string) {
  void send(id, { type: "end_aside" });
  set(({ views }) => ({ views: { ...views, [id]: { ...(views[id] ?? emptyView), asides: [] } } }));
}

/** Brings what a session did in its own copy into the project. */
export function bringBack(id: string) {
  void send(id, { type: "bring_back" });
}

export async function archive(id: string, archived: boolean) {
  const copy = archived && get().sessions[id]?.copy;
  // An open terminal would keep the copy from being removed.
  if (copy) for (const { cwd, terminal_id } of get().terminals) if (cwd === copy) closeTerminal(terminal_id);
  const done = await attempt(async () => {
    await call("sessions/archive", { session_id: id, archived });
    return true;
  });
  const session = get().sessions[id];
  if (!done || !session) return;
  set(({ sessions }) => ({ sessions: { ...sessions, [id]: { ...session, archived } } }));
  if (archived && get().active === id) openSession(null);
}

export async function pickFolder() {
  const cwd = await attempt(() => call("app/pick_folder", {}));
  if (cwd) chooseFolder(cwd);
}
export function chooseFolder(cwd: string) {
  set({ folder: cwd, project: null, ...noChoice });
  void loadProject(cwd);
}

const noChoice = { newModel: null, newEffort: null, newMode: null, newCopy: null };

/** Makes the next new session one of this project. */
export function chooseProject(id: string) {
  const project = get().projectList[id];
  if (!project) return;
  set({ folder: project.cwd, project: id, ...noChoice });
  void loadProject(project.cwd);
}

/** How a new session starts, as far as the user or its project say something about it. */
export function newDefaults({ project, projectList, newMode, newCopy, mode, ownCopy }: Pick<State, "project" | "projectList" | "newMode" | "newCopy" | "mode" | "ownCopy">) {
  const own = project ? projectList[project] : undefined;
  return { mode: newMode ?? own?.mode ?? mode, copy: newCopy ?? (own ? !!own.copy : ownCopy) };
}

export function setOwnCopy(copy: boolean) {
  set(get().project ? { newCopy: copy } : { ownCopy: copy });
}

/** The user's project of the open session, or the one of the next new session. */
export function useOwnProject(): Project | undefined {
  return useStore(({ active, sessions, project, projectList }) => (active ? projectOf(sessions[active], projectList) : project ? projectList[project] : undefined));
}

/** Changes a project. Returns whether it worked. */
export async function changeProject(id: string, change: Partial<ProjectText>): Promise<boolean> {
  const project = get().projectList[id];
  if (!project) return false;
  const saved = await attempt(() => call("projects/save", { id, project: { ...textOf(project), ...change } }));
  if (saved) showProject(saved);
  // Its folder can be another one now.
  if (saved && get().project === id) chooseProject(id);
  return !!saved;
}

export async function makeProject(project: ProjectText, sessions: string[]): Promise<boolean> {
  const made = await attempt(() => call("projects/save", { project }));
  if (!made) return false;
  showProject(made);
  if (sessions.length > 0) await moveSessions(sessions, made.id);
  chooseProject(made.id);
  openProjects(made.id);
  return true;
}

function showProject(project: Project) {
  set(({ projectList }) => ({ projectList: { ...projectList, [project.id]: project } }));
}

/** Puts sessions into a project, or takes them out of theirs. */
export async function moveSessions(ids: string[], project: string | null) {
  // Those that could be moved are in the list of sessions that follows.
  await attempt(() => call("sessions/move", { session_ids: ids, project }));
  const sessions = await attempt(() => call("sessions/list", {}));
  if (sessions) set({ sessions: Object.fromEntries(sessions.map((session) => [session.session_id, session])) });
  renewAll(ids);
}

/** Open sessions hear of their new project. */
function renewAll(ids: string[]) {
  for (const id of ids) {
    if (!get().views[id]) continue;
    outdated.add(id);
    void renew(id);
  }
}

/** Deletes a project with its files. Its sessions stay, in the archive if the user wants that. */
export async function deleteProject(id: string, archiveSessions: boolean) {
  const own = Object.values(get().sessions).filter((session) => session.project === id);
  const done = await attempt(async () => {
    await call("projects/delete", { id });
    return true;
  });
  await loadProjects();
  if (!done) return;
  if (archiveSessions) for (const session of own) if (!session.archived) await archive(session.session_id, true);
  // Archiving the open session would show the page for a new one.
  if (get().projectPage === null) openProjects();
  renewAll(own.filter((session) => !archiveSessions || session.archived).map((session) => session.session_id));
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

/** Starts a message that names a file of a project. */
export function mentionFile(key: string, name: string) {
  const { text } = get().drafts[key] ?? emptyDraft;
  setDraft(key, { text: `${text && !/\s$/.test(text) ? `${text} ` : text}@${name} ` });
  setTimeout(() => document.getElementById("prompt")?.focus());
}

/** The folder that the panes beside the chat show. */
export function useFolder(): string | null {
  return useStore(shownFolder);
}
export function shownFolder({ active, sessions, folder }: Pick<State, "active" | "sessions" | "folder">): string | null {
  return active ? placeOf(sessions[active]) : folder;
}

/** The project that is shown. Its settings count, also for a session in a copy of it. */
export function useProject(): string | null {
  return useStore(({ active, sessions, folder }) => (active ? (sessions[active]?.cwd ?? null) : folder));
}

/** The folder that a session works in: its own copy of the project, or the project itself. */
export function placeOf(session: SessionInfo): string;
export function placeOf(session?: SessionInfo): string | null;
export function placeOf(session?: SessionInfo): string | null {
  return session ? (session.copy ?? session.cwd) : null;
}

export function sessionTitle(session: Pick<SessionInfo, "name" | "preview">): string {
  return session.name || session.preview.split("\n")[0]?.trim() || "New session";
}

/** What the back button of a phone does. Returns whether there was something to go back from. */
export function goBack(): boolean {
  const { settingsPage, projectPage, pane, openFile, openChange, agent, drawer, computer } = get();
  // Dialogs and menus close with this key.
  if (document.querySelector("dialog[open], [role=menu]")) {
    const target = document.activeElement?.closest("dialog, [role=menu]") ?? document.querySelector("[role=menu]");
    target?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    document.querySelector<HTMLDialogElement>("dialog[open]")?.close();
  } else if (settingsPage) closeSettings();
  else if (projectPage && !drawer) closeProjects();
  else if (pane === "files" && openFile) set({ openFile: null, openLine: null });
  else if (pane === "changes" && openChange) set({ openChange: null });
  else if (pane) set({ pane: null });
  else if (agent) openAgent(null);
  else if (!drawer && computer) set({ drawer: true });
  else return false;
  return true;
}

export function togglePane(pane: Pane) {
  set((state) => ({ pane: state.pane === pane ? null : pane }));
}

/** The path in the project of a file that a text names. The name can leave out the folders above it. */
export async function findFile(cwd: string, name: string): Promise<string> {
  let path = name.replace(/\\/g, "/");
  const root = `${cwd.replace(/\\/g, "/").replace(/\/$/, "")}/`;
  if (path.toLowerCase().startsWith(root.toLowerCase())) path = path.slice(root.length);
  else {
    const found = await call("workspace/find", { cwd, query: path }).catch((): string[] => []);
    if (!found.includes(path)) path = found.find((one) => one.endsWith(`/${path}`)) ?? path;
  }
  return path;
}

export async function openFile(name: string, line?: number) {
  const cwd = shownFolder(get());
  if (!cwd) return;
  const path = await findFile(cwd, name);
  set({ pane: "files", openFile: path, openLine: line ?? null });
}

export async function loadEditors() {
  // Without the desktop app, there is nothing that could open them.
  set({ editors: await call("editor/list", {}).catch(() => []) });
}

/** Opens a file in the editor of the user, or in the one that is given. */
export async function openInEditor(name: string, line?: number, editor = chosenEditor(get())?.id): Promise<void> {
  const cwd = shownFolder(get());
  if (!cwd) return;
  if (!editor) return pickEditor((picked) => openInEditor(name, line, picked));
  await attempt(async () => call("editor/open", { cwd, path: await findFile(cwd, name), line, editor }));
}

/** Lets the user choose any program as the editor. */
export async function pickEditor(then?: (editor: string) => unknown) {
  // Elsewhere, programs have no ending.
  const extensions = navigator.userAgent.includes("Windows") ? ["exe"] : ["*"];
  const editor = await attempt(() => call("app/pick_file", { title: "Choose your editor", kind: "Programs", extensions }));
  if (!editor) return;
  set({ editor });
  await then?.(editor);
}

/** Returns whether it worked. */
export async function copy(text: string): Promise<boolean> {
  try {
    if (isPhone) await call("app/copy", { text });
    else await navigator.clipboard.writeText(text);
    toast("Copied.");
    return true;
  } catch {
    toast("The clipboard cannot be used right now.", true);
    return false;
  }
}

/** Shows the findings of a review beside the chat, with one of them open. */
export function openReview(id: string, finding: string) {
  set({ pane: "review", openReview: id, openFinding: finding });
}

/** Shows the latest review, at the first finding that is still open. */
export function openLatestReview() {
  const { active, views } = get();
  const review = active && latestReview(views[active]?.entries ?? []);
  const first = review ? review.findings.find(isOpen) : undefined;
  set({ pane: "review", openReview: null, openFinding: first ? keyOf(first) : null });
}

export function markFinding(session: string, { item, index }: Finding, mark: Finding["mark"]) {
  return send(session, { type: "mark_finding", item_id: item, index, mark });
}

/** Asks the agent to fix findings. Returns whether it was asked. */
export async function fixFindings(session: string, findings: Finding[]): Promise<boolean> {
  if (!(await sendTo(session, fixMessage(findings)))) return false;
  await Promise.all(findings.map((finding) => markFinding(session, finding, "sent")));
  return true;
}

/** Starts a message about a finding, for the user to finish. */
export function askAbout(session: string, finding: Finding) {
  const { text } = get().drafts[session] ?? emptyDraft;
  const place = placeText(finding);
  const about = `About the finding "${finding.title}"${place && ` in ${place}`}: `;
  setDraft(session, { text: text ? `${text.trimEnd()}\n${about}` : about });
  // In a narrow window, the panel covers the prompt box.
  if (window.innerWidth <= 900) set({ pane: null });
  setTimeout(() => document.getElementById("prompt")?.focus());
}

export function addComment(cwd: string, comment: Comment) {
  set(({ comments }) => ({ comments: { ...comments, [cwd]: [...(comments[cwd] ?? []), comment] } }));
}
export function removeComment(cwd: string, id: string) {
  set(({ comments }) => ({
    comments: { ...comments, [cwd]: (comments[cwd] ?? []).filter((comment) => comment.id !== id) },
  }));
}
export async function sendComments(cwd: string) {
  const comments = get().comments[cwd] ?? [];
  if (comments.length === 0 || !(await sendMessage(commentsMessage(comments)))) return;
  set((state) => ({ comments: { ...state.comments, [cwd]: [] } }));
}

export async function openTerminal(
  cwd: string,
  options: { title?: string; command?: import("./api").ProgramCommand; folder?: string } = {},
) {
  const { title, command, folder } = options;
  const terminal = await attempt(() =>
    call("terminal/open", { cwd, folder, cols: 80, rows: 24, title, command }),
  );
  if (!terminal) return;
  set((state) => ({
    terminals: [...state.terminals, terminal],
    terminal: { ...state.terminal, [cwd]: terminal.terminal_id },
  }));
}

export function closeTerminal(id: string) {
  const { terminals, terminal } = get();
  const closed = terminals.find((t) => t.terminal_id === id);
  if (closed?.ended === undefined) void attempt(() => call("terminal/close", { terminal_id: id }));
  const left = terminals.filter((t) => t.terminal_id !== id);
  const cwd = closed?.cwd ?? "";
  const next = left.findLast((t) => t.cwd === cwd)?.terminal_id;
  set({
    terminals: left,
    terminal: terminal[cwd] === id ? { ...terminal, [cwd]: next ?? "" } : terminal,
  });
}

const UNCOMMITTED =
  "the changes that are not committed yet. If there are none, the commits of this branch that the main branch does not have.";

export interface SlashCommand {
  name: string;
  description: string;
  /** Whether it takes text after its name. */
  takesText?: boolean;
  run: (text: string) => void;
}

const settingsCommands: SlashCommand[] = [
  { name: "config", description: "Open the settings", run: () => openSettings() },
  { name: "projects", description: "Show your projects, with their instructions and files", run: () => openProjects() },
  { name: "models", description: "Set up models, and start the ones on this computer", run: () => openSettings("models") },
  { name: "mcp", description: "Set up MCP servers", run: () => openSettings("mcp") },
  { name: "schedule", description: "Tasks that start a session at set times", run: () => openSettings("schedule") },
];

/** What `/` offers in the prompt box. */
export function slashCommands(active: string | null, project?: ProjectInfo): SlashCommand[] {
  const own: SlashCommand[] = [];
  if (active) {
    own.push(
      {
        name: "btw",
        description: "Ask something on the side, also while Pony works. It does not hear of it",
        takesText: true,
        run: (question) => {
          set({ pane: "aside" });
          if (question.trim()) void send(active, { type: "ask_aside", text: question.trim() });
        },
      },
      {
        name: "undo",
        description: "Take back the last turn, with its changes to files. /undo files keeps the chat",
        takesText: true,
        run: (text) => void send(active, { type: "undo", conversation: text.trim() !== "files" }),
      },
      {
        name: "rewind",
        description: "Go back to any of your messages, with the files, the chat, or both",
        run: () => set({ rewinding: true }),
      },
      {
        name: "redo",
        description: "Bring back the files that the last undo changed",
        run: () => void send(active, { type: "redo" }),
      },
      {
        name: "compact",
        description: "Replace the conversation with a summary, to make room",
        run: () => void send(active, { type: "compact" }),
      },
      {
        name: "context",
        description: "Show what fills the context",
        run: () => set({ contextOpen: true }),
      },
      {
        name: "tasks",
        description: "Show the agents, the commands in the background and the steps",
        run: () => set({ pane: "tasks" }),
      },
      {
        name: "rename",
        description: "Name this session",
        takesText: true,
        run: (name) => {
          if (name.trim()) void send(active, { type: "rename", name: name.trim() });
        },
      },
      {
        name: "branch",
        description: "Go on in a copy, and keep this session as it is",
        run: () => void branch(active),
      },
      ...(get().sessions[active]?.copy
        ? [
            {
              name: "merge",
              description: "Bring the changes from this session's copy into the project",
              run: () => bringBack(active),
            },
          ]
        : []),
      { name: "new", description: "Start a new session", run: () => openSession(null) },
    );
  }
  // Without a name, they open the menu that the prompt box has for it.
  const menu = (id: "model-menu" | "mode-menu") => setTimeout(() => document.getElementById(id)?.click());
  own.push(
    {
      name: "model",
      description: "Choose the model. /model <name> takes one that is not in the list",
      run: (name) => void (name.trim() ? configure({ model: name.trim() }) : menu("model-menu")),
    },
    { name: "mode", description: "Choose what Pony may do without asking", run: () => void menu("mode-menu") },
    ...(isPhone ? [] : settingsCommands),
  );
  const prompt = (text: string, more: string) => void sendMessage(more.trim() ? `${text}\n\n${more.trim()}` : text);
  own.push(
    {
      name: "commit",
      description: "Commit the changes",
      takesText: true,
      run: (more) => prompt(COMMIT, more),
    },
    {
      name: "pr",
      description: "Open a pull request, or show the one of this branch. /pr fix and /pr merge follow it",
      takesText: true,
      run: (text) => {
        const [word, off] = text.trim().split(/\s+/);
        const pull = active && get().sessions[active]?.github?.pull;
        if (active && (word === "fix" || word === "merge")) void followPull(active, { [word]: off !== "off" });
        else if (pull && !word) set({ pane: "changes" });
        else prompt(PULL, text.trim().replace(/^open\b/, ""));
      },
    },
    {
      name: "review",
      description: "Look for bugs in the current changes, or in what you name",
      takesText: true,
      run: (what) => void sendMessage(`${REVIEW}${what.trim() || UNCOMMITTED}`),
    },
    {
      name: "coordinate",
      description: "Let several agents work on a goal at the same time",
      takesText: true,
      run: (goal) => {
        if (goal.trim()) prompt(COORDINATE, `The goal: ${goal.trim()}`);
        else toast("Write the goal after /coordinate.", true);
      },
    },
    {
      name: "init",
      description: "Write an AGENTS.md that tells Pony about this project",
      takesText: true,
      run: (more) => prompt(INIT, more),
    },
  );
  const skills = (project?.skills ?? []).filter(({ name }) => !own.some((c) => c.name === name));
  return [
    ...own,
    ...skills.map(({ name, description }) => ({
      name,
      description,
      takesText: true,
      run: (text: string) =>
        void sendMessage(`Use the skill ${name}.${text.trim() ? ` ${text.trim()}` : ""}`),
    })),
  ];
}
