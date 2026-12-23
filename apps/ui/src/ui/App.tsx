import {
  ArrowLeft,
  ChevronDown,
  Ellipsis,
  FileDiff,
  FolderKanban,
  FolderTree,
  Globe,
  Keyboard,
  ListChecks,
  Maximize2,
  MessageCircleQuestionMark,
  Minimize2,
  PanelLeft,
  PanelRight,
  SearchCheck,
  SquareTerminal,
  X,
} from "lucide-react";
import { useEffect, useRef } from "react";
import { isPhone } from "../platform";
import { emptyView, latestReview, running } from "../session";
import { closeProjects, openProjects } from "../projectStore";
import {
  attempt,
  call,
  closeSettings,
  type Detail,
  dismissToast,
  loadProject,
  lookAtPull,
  openAgent,
  openLatestReview,
  openSession,
  openSettings,
  type Pane,
  placeOf,
  refreshChanges,
  send,
  sendComments,
  sessionTitle,
  shownFolder,
  togglePane,
  useFolder,
  useOwnProject,
  useProject,
  useStore,
} from "../store";
import { agentsOf, RunningBar } from "./Activity";
import { AgentChat } from "./Agent";
import { ApprovalCard, QuestionCard } from "./Approval";
import { Chat, Shoe } from "./Chat";
import { ContextDialog } from "./ContextUse";
import { Composer } from "./Composer";
import { ContextMenu } from "./ContextMenu";
import { LineCounts } from "./Diff";
import { MessageList } from "./GoBack";
import { SidePanel } from "./Panes";
import { Divider, folderName, IconButton, Menu } from "./parts";
import { PairPage, PhoneSettings } from "./Phone";
import { Guard } from "./Guard";
import { DeleteDialog, MoveDialog, Projects } from "./Projects";
import { Rail } from "./Rail";
import { Settings } from "./settings/Settings";
import { sessionMenu } from "./SessionRow";
import { Sidebar } from "./Sidebar";

const DETAILS: Record<Detail, [string, string]> = {
  normal: ["Normal", "Tool calls in one line each time"],
  thinking: ["Thinking", "Also what the model thinks"],
  verbose: ["Everything", "Every call with its output"],
};

const KEYS: [string, string][] = [
  ["Ctrl+N", "New session"],
  ["Ctrl+Tab", "Next session"],
  ["Ctrl+Shift+Tab", "Previous session"],
  ["Esc", "Stop the current work"],
  ["Shift+Tab", "Next permission mode"],
  ["Tab or →", "Take the message that Pony suggests"],
  ["↑", "Your earlier messages, in an empty prompt box"],
  ["1 to 9", "Pick from an open menu"],
  ["Ctrl+Enter", "Allow once, or send the review comments"],
  ["Ctrl+B", "Sessions"],
  ["Ctrl+Shift+A", "Tasks and agents"],
  ["Ctrl+;", "Side chat: ask something while Pony works"],
  ["Ctrl+Shift+D", "Changes"],
  ["Ctrl+`", "Terminal"],
  ["Ctrl+Shift+B", "Browser"],
  ["Ctrl+Shift+F", "Files"],
  ["Ctrl+\\", "Close the panel"],
  ["Ctrl+click", "Open a file or a line in your editor"],
  ["Ctrl+O", "How much of the work to show"],
  ["Ctrl+Shift+M", "Permission mode"],
  ["Ctrl+Shift+I", "Model and effort"],
  ["Ctrl+,", "Settings"],
  ["Ctrl+/", "This list"],
];

const PANES: [Pane, string, string, typeof Globe][] = [
  ["tasks", "Tasks and agents", "Ctrl+Shift+A", ListChecks],
  ["aside", "Side chat", "Ctrl+;", MessageCircleQuestionMark],
  ["changes", "Changes", "Ctrl+Shift+D", FileDiff],
  ["review", "Review", "", SearchCheck],
  ["terminal", "Terminal", "Ctrl+`", SquareTerminal],
  ["browser", "Browser", "Ctrl+Shift+B", Globe],
  ["files", "Files", "Ctrl+Shift+F", FolderTree],
];
/** What most people look at while Pony works. The others are in a menu, and those that need the computer itself are not on a phone. */
const isButton = ([id]: (typeof PANES)[number]) => id === "tasks" || id === "changes";
const BUTTONS = PANES.filter(isButton);
const IN_MENU = PANES.filter((one) => !isButton(one) && !(isPhone && ["terminal", "browser"].includes(one[0])));
const BUTTON_NAMES: Partial<Record<Pane, string>> = { tasks: "Tasks", changes: "Changes" };

/** The review also opens at its next finding. */
const pick = (id: Pane) => (id === "review" && useStore.getState().pane !== id ? openLatestReview() : togglePane(id));

const isNarrow = () => window.innerWidth < 760;

function toggleSidebar() {
  if (isNarrow()) useStore.setState((state) => ({ drawer: !state.drawer }));
  else useStore.setState((state) => ({ sidebar: !state.sidebar }));
}

function step(by: number) {
  const { sessions, active } = useStore.getState();
  const ids = Object.values(sessions)
    .filter((session) => !session.archived)
    .sort((a, b) => b.updated_ms - a.updated_ms)
    .map((session) => session.session_id);
  if (ids.length === 0) return;
  const at = active ? ids.indexOf(active) : by > 0 ? -1 : 0;
  openSession(ids[(at + by + ids.length) % ids.length]!);
}

function useKeys(showKeys: () => void) {
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const { active, views, pane, detail } = useStore.getState();
      const ctrl = event.ctrlKey || event.metaKey;
      const { code, shiftKey: shift } = event;
      const done = (action: () => void) => {
        event.preventDefault();
        action();
      };
      if (event.key === "Escape") {
        // Holding the key to leave an agent must not stop the session too.
        if (event.repeat) return;
        // In a terminal and in dialogs it has its own meaning.
        if (useStore.getState().settingsPage) {
          // What is written in a field is not thrown away by accident.
          if (!(event.target as HTMLElement).closest?.("input, textarea, select")) done(closeSettings);
          return;
        }
        if (useStore.getState().projectPage) {
          if (!(event.target as HTMLElement).closest?.("input, textarea, select, dialog")) done(closeProjects);
          return;
        }
        const inside = (event.target as HTMLElement).closest?.(".terminal, dialog, .editor");
        if (useStore.getState().agent && !inside) done(() => openAgent(null));
        else if (active && views[active]?.workingSince && !inside) done(() => void send(active, { type: "interrupt" }));
        return;
      }
      if (!ctrl || event.altKey) return;
      if (code === "Tab") return done(() => step(shift ? -1 : 1));
      if (shift) {
        const panes: Record<string, Pane> = { KeyA: "tasks", KeyD: "changes", KeyB: "browser", KeyF: "files" };
        const menus: Record<string, string> = { KeyM: "mode-menu", KeyI: "model-menu" };
        if (panes[code]) done(() => togglePane(panes[code]!));
        else if (menus[code]) done(() => document.getElementById(menus[code]!)?.click());
        return;
      }
      if (code === "KeyN") done(() => openSession(null));
      else if (code === "KeyB") done(toggleSidebar);
      else if (code === "Backquote") done(() => togglePane("terminal"));
      else if (code === "Backslash") done(() => useStore.setState({ pane: null }));
      else if (code === "Semicolon") done(() => togglePane("aside"));
      else if (code === "Slash") done(showKeys);
      else if (code === "Comma") done(() => ([null, "schedule"].includes(useStore.getState().settingsPage) ? openSettings() : closeSettings()));
      else if (code === "KeyO") {
        const all = Object.keys(DETAILS) as Detail[];
        done(() => useStore.setState({ detail: all[(all.indexOf(detail) + 1) % all.length] }));
      } else if (code === "Enter" && pane === "changes" && !(active && views[active]?.approvals.length)) {
        const state = useStore.getState();
        const cwd = shownFolder(state);
        if (cwd) done(() => void sendComments(cwd));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}

function useTheme() {
  const theme = useStore((state) => state.theme);
  // Before that, nothing takes a request.
  const connected = useStore((state) => state.computer !== undefined);
  useEffect(() => {
    const dark = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const isDark = theme === "system" ? dark.matches : theme === "dark";
      document.documentElement.dataset.theme = isDark ? "dark" : "light";
      if (isPhone && connected) void call("app/theme", { dark: isDark }).catch(() => {});
    };
    apply();
    dark.addEventListener("change", apply);
    return () => dark.removeEventListener("change", apply);
  }, [theme, connected]);
}

export function App() {
  const computer = useStore((state) => state.computer);
  useTheme();
  if (!isPhone || computer) return <Main />;
  return (
    <>
      {computer === null && <PairPage />}
      <Toasts />
    </>
  );
}

function Main() {
  const { active, sidebar, sidebarWidth, pane, paneWide, panelWidth, rail, drawer, connection, settingsPage, projectPage, rewinding } = useStore();
  const session = useStore((state) => (active ? state.sessions[active] : undefined));
  const view = useStore((state) => (active ? (state.views[active] ?? emptyView) : undefined));
  const covered = !!settingsPage || !!projectPage;
  const cwd = useFolder();
  const project = useProject();
  const keys = useRef<HTMLDialogElement>(null);
  const showKeys = () => keys.current?.showModal();
  useKeys(showKeys);
  // The user may have changed files elsewhere.
  useEffect(() => {
    if (!cwd || !project || connection !== "ready") return;
    void refreshChanges(cwd);
    void loadProject(project);
    const back = () => {
      void refreshChanges(cwd);
      lookAtPull();
    };
    window.addEventListener("focus", back);
    return () => window.removeEventListener("focus", back);
  }, [cwd, project, connection]);
  const title = session ? (view?.name ?? sessionTitle(session)) : "New session";
  useEffect(() => {
    document.title = session ? `${title} – Pony` : "Pony";
  }, [title, session]);
  const agentId = useStore((state) => state.agent);
  const agent = (view?.agents.length ? view.agents : session?.agents)?.find(({ id }) => id === agentId);
  const question = view?.approvals[0];
  const Card = question?.choices?.length ? QuestionCard : ApprovalCard;
  return (
    <div className={`app ${drawer ? "drawer" : ""} ${sidebar ? "" : "no-sidebar"}`}>
      <div className="sidebar-place" style={{ width: sidebarWidth }}>
        <Guard what="The list of sessions">
          <Sidebar />
        </Guard>
      </div>
      {drawer && <button type="button" className="shade" aria-label="Close the list" onClick={toggleSidebar} />}
      {sidebar && (
        <Divider
          label="Width of the session list"
          side="left"
          min={200}
          max={420}
          value={sidebarWidth}
          onChange={(width) => useStore.setState({ sidebarWidth: width })}
        />
      )}
      <div className="stage">
        {!covered && <TitleBar title={title} showKeys={showKeys} />}
        {connection === "lost" && <Lost />}
        <Guard what="This page" of={settingsPage ?? projectPage}>
          {settingsPage && (isPhone ? <PhoneSettings /> : <Settings page={settingsPage} />)}
          {projectPage && <Projects page={projectPage} />}
        </Guard>
        <div hidden={covered} className={`columns ${pane ? "with-pane" : ""} ${pane && paneWide ? "wide" : ""}`}>
          <main>
            <Guard what="This chat" of={agentId ?? active}>
              {session && agent ? (
                <AgentChat session={session} agent={agent} key={agent.id} />
              ) : session && view ? (
                <>
                  <Chat id={session.session_id} view={view} key={session.session_id} />
                  <div className="bottom">
                    {question && (
                      <Guard key={question.id} what="Pony's question">
                        <Card session={session.session_id} approval={question} more={view.approvals.length - 1} />
                      </Guard>
                    )}
                    <RunningBar session={session} view={view} />
                    <Composer view={view} />
                  </div>
                  {rewinding && <MessageList session={session.session_id} view={view} />}
                </>
              ) : (
                <NewSession />
              )}
            </Guard>
          </main>
          {pane ? (
            <>
              {!paneWide && (
                <Divider
                  label="Width of the panel"
                  side="right"
                  min={320}
                  max={1400}
                  value={panelWidth}
                  onChange={(width) => useStore.setState({ panelWidth: width })}
                />
              )}
              <aside className="panel" style={paneWide ? undefined : { width: panelWidth }} aria-label={PANES.find(([id]) => id === pane)?.[1]}>
                <Guard what="This panel" of={`${pane} ${active}`}>
                  <SidePanel pane={pane} />
                </Guard>
              </aside>
            </>
          ) : (
            rail &&
            session &&
            view && (
              <Guard what="The details" of={active}>
                <Rail session={session} view={view} />
              </Guard>
            )
          )}
        </div>
      </div>
      <ContextMenu />
      <KeyList dialog={keys} />
      <ContextDialog />
      <MoveDialog />
      <DeleteDialog />
      <Toasts />
    </div>
  );
}

function TitleBar({ title, showKeys }: { title: string; showKeys: () => void }) {
  const { active, pane, paneWide, rail, detail, views, naming } = useStore();
  const session = useStore((state) => (active ? state.sessions[active] : undefined));
  const project = useOwnProject();
  const changes = useStore((state) => (session ? state.changes[placeOf(session)] : undefined));
  const agents = agentsOf(session, active ? views[active] : undefined);
  const now = running(agents, session?.background ?? []);
  const atWork = now.agents.length + now.commands.length;
  const hasReview = !!active && !!latestReview(views[active]?.entries ?? []);
  const fits = ([id]: (typeof PANES)[number]) => id !== "review" || hasReview || pane === id;
  const opened = IN_MENU.find(([id]) => id === pane);
  const setNaming = (naming: boolean) => useStore.setState({ naming });
  const added = changes?.files.reduce((sum, file) => sum + file.added, 0) ?? 0;
  const removed = changes?.files.reduce((sum, file) => sum + file.removed, 0) ?? 0;
  const rename = (name: string) => {
    setNaming(false);
    if (active && name.trim() && name.trim() !== title) void send(active, { type: "rename", name: name.trim() });
  };
  return (
    <header className="title-bar">
      <IconButton label="Sessions" keys="Ctrl+B" onClick={toggleSidebar}>
        {isPhone ? <ArrowLeft size={20} /> : <PanelLeft size={17} />}
      </IconButton>
      {naming && session ? (
        <input
          className="rename"
          aria-label="Name of the session"
          autoFocus
          defaultValue={title}
          onFocus={(event) => event.target.select()}
          onBlur={(event) => rename(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") rename(event.currentTarget.value);
            if (event.key === "Escape") {
              event.stopPropagation();
              setNaming(false);
            }
          }}
        />
      ) : (
        <h1 title={title} onDoubleClick={() => setNaming(true)}>
          {title}
        </h1>
      )}
      {session && project && (
        <button type="button" className="title-project" title="Open the project" onClick={() => openProjects(project.id)}>
          <FolderKanban size={14} /> <span className="cut">{project.name}</span>
        </button>
      )}
      {session && !project && <span className="title-folder">{folderName(session.cwd)}{session.copy && ", a copy"}</span>}
      {session?.copy && project && <span className="title-folder">a copy</span>}
      <Menu
        label="More"
        className="icon"
        button={<Ellipsis size={17} />}
        items={[
          ...(session
            ? [...sessionMenu(session), "line" as const]
            : []),
          ...(isPhone ? IN_MENU.filter(fits).map(([id, label, , Icon]) => ({ label, icon: <Icon size={15} />, onPick: () => pick(id) })) : []),
          ...(isPhone ? ["line" as const] : []),
          { heading: "Show" },
          ...(Object.keys(DETAILS) as Detail[]).map((value) => ({
            label: DETAILS[value][0],
            hint: DETAILS[value][1],
            checked: detail === value,
            onPick: () => useStore.setState({ detail: value }),
          })),
          ...(isPhone ? [] : ["line" as const, { label: "Keyboard shortcuts", icon: <Keyboard size={15} />, onPick: showKeys }]),
        ]}
      />
      <span className="space" />
      {BUTTONS.map(([id, label, keys, Icon]) => (
        <IconButton key={id} className="named" label={label} keys={keys} active={pane === id} onClick={() => pick(id)}>
          <Icon size={17} />
          <span className="wide-only">{BUTTON_NAMES[id]}</span>
          {id === "tasks" && atWork > 0 && <span className="count">{atWork}</span>}
          {id === "changes" && added + removed > 0 && pane !== id && <LineCounts added={added} removed={removed} />}
        </IconButton>
      ))}
      {!isPhone && (
        <Menu
          end
          label="Open a panel"
          className={`icon named ${opened ? "active" : ""}`}
          button={
            <>
              {opened ? opened[1] : "Open"} <ChevronDown size={14} />
            </>
          }
          items={IN_MENU.filter(fits).map(([id, label, keys, Icon]) => ({ label, hint: keys, icon: <Icon size={15} />, checked: pane === id, onPick: () => pick(id) }))}
        />
      )}
      {pane ? (
        <IconButton
          className="wide-only"
          label={paneWide ? "Show the chat too" : "Use the whole window"}
          onClick={() => useStore.setState({ paneWide: !paneWide })}
        >
          {paneWide ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
        </IconButton>
      ) : (
        session && (
          <IconButton className="wide-only rail-button" label="Session details" active={rail} onClick={() => useStore.setState({ rail: !rail })}>
            <PanelRight size={17} />
          </IconButton>
        )
      )}
    </header>
  );
}

function NewSession() {
  const { connection, folder } = useStore();
  const project = useStore((state) => (folder ? state.projects[folder] : undefined));
  const own = useOwnProject();
  return (
    <div className="new-session">
      <div>
        <h2>
          {connection === "connecting" ? (
            <>
              <Shoe size={26} /> {isPhone ? "Connecting" : "Starting Pony"}
            </>
          ) : folder ? (
            `What's next in ${own?.name ?? folderName(folder)}?`
          ) : (
            "Where should Pony work?"
          )}
        </h2>
        <Composer />
        {project && !project.sandboxed && (
          <p className="hint">Commands run without a sandbox here, so check them well before you allow them.</p>
        )}
      </div>
    </div>
  );
}

function Lost() {
  const { connectionError, otherVersion } = useStore();
  return (
    <div className="lost" role="alert">
      <span>{connectionError ?? "Pony's background process does not answer."}</span>
      {otherVersion ? (
        <button type="button" onClick={() => void attempt(() => call("daemon/restart", {}))}>
          Stop it and start this version
        </button>
      ) : (
        <button type="button" onClick={() => void attempt(() => call("daemon/retry", {}))}>
          Try again
        </button>
      )}
    </div>
  );
}

function KeyList({ dialog }: { dialog: React.RefObject<HTMLDialogElement | null> }) {
  return (
    <dialog
      ref={dialog}
      className="keys"
      aria-label="Keyboard shortcuts"
      onClick={(event) => event.target === dialog.current && dialog.current?.close()}
    >
      <header>
        <h2>Keyboard shortcuts</h2>
        <IconButton label="Close" onClick={() => dialog.current?.close()}>
          <X size={16} />
        </IconButton>
      </header>
      <dl>
        {KEYS.map(([key, what]) => (
          <div key={key}>
            <dt>{what}</dt>
            <dd>
              <kbd>{key}</kbd>
            </dd>
          </div>
        ))}
      </dl>
    </dialog>
  );
}

function Toasts() {
  const toasts = useStore((state) => state.toasts);
  return (
    <div className="toasts" role="status">
      {toasts.map(({ id, text, error }) => (
        <div key={id} className={error ? "error" : ""}>
          {text}
          <IconButton label="Dismiss" onClick={() => dismissToast(id)}>
            <X size={14} />
          </IconButton>
        </div>
      ))}
    </div>
  );
}
