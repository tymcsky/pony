import {
  Archive,
  ArchiveRestore,
  Bell,
  CircleStop,
  BellOff,
  CalendarClock,
  Copy,
  Ellipsis,
  FolderInput,
  FolderKanban,
  FolderOpen,
  ListFilter,
  Monitor,
  Moon,
  Pencil,
  Plus,
  Search,
  Settings,
  Sun,
  Trash2,
} from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import type { Project, SessionInfo } from "../api";
import { isPhone } from "../platform";
import { groupByProject, projectOf } from "../projects";
import { isActive } from "../session";
import { openProjects } from "../projectStore";
import {
  archive,
  placeOf,
  attempt,
  branch,
  call,
  chooseFolder,
  chooseProject,
  closeSettings,
  openAgent,
  openSession,
  openSettings,
  sessionTitle,
  stopAgent,
  type Theme,
  useStore,
} from "../store";
import { showMenu } from "./ContextMenu";
import { age, folderName, IconButton, Menu, type MenuItem } from "./parts";

const STATES = { needs_you: "Needs you", working: "Working", idle: "Idle" } as const;

interface Shown {
  key: string;
  title: string;
  project?: Project;
  folder?: string;
  sessions: SessionInfo[];
}

function byState(sessions: SessionInfo[]): Shown[] {
  return (Object.keys(STATES) as (keyof typeof STATES)[])
    .map((state) => ({ key: state, title: STATES[state], sessions: sessions.filter((session) => session.state === state) }))
    .filter(({ sessions }) => sessions.length > 0);
}

export function Sidebar() {
  const { sessions, projectList, projectPage, active, grouping, showArchived, theme, notify, computer, connection } = useStore();
  const settingsPage = useStore((state) => state.settingsPage);
  const settingsOpen = settingsPage !== null;
  const covered = settingsOpen || projectPage !== null;
  const [query, setQuery] = useState("");
  // The ages of the sessions go on without events.
  const [, tick] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => tick((count) => count + 1), 30_000);
    return () => clearInterval(timer);
  }, []);
  const wanted = query.trim().toLowerCase();
  const shown = Object.values(sessions)
    .filter((session) => !!session.archived === showArchived)
    .filter((s) => !wanted || `${sessionTitle(s)} ${s.cwd} ${projectOf(s, projectList)?.name ?? ""}`.toLowerCase().includes(wanted))
    .sort((a, b) => b.updated_ms - a.updated_ms);
  const groups: Shown[] =
    grouping === "none"
      ? shown.length > 0
        ? [{ key: "all", title: "Sessions", sessions: shown }]
        : []
      : grouping === "state"
        ? byState(shown)
        : groupByProject(shown, projectList, !wanted && !showArchived).map((group) => ({ ...group, title: group.project?.name ?? folderName(group.folder ?? "") }));
  const themes: [Theme, string, typeof Sun][] = [
    ["system", "Like the system", Monitor],
    ["light", "Light", Sun],
    ["dark", "Dark", Moon],
  ];
  return (
    <nav className="sidebar" aria-label="Sessions">
      <div className="sidebar-top">
        <button
          type="button"
          className={`new ${active === null && !covered ? "active" : ""}`}
          title="New session (Ctrl+N)"
          onClick={() => openSession(null)}
        >
          <Plus size={16} /> New session
        </button>
        <button type="button" className={`new ${projectPage === "all" || projectPage === "new" ? "active" : ""}`} onClick={() => openProjects()}>
          <FolderKanban size={16} /> Projects
        </button>
        {!isPhone && (
          <button type="button" className={`new ${settingsPage === "schedule" ? "active" : ""}`} onClick={() => openSettings("schedule")}>
            <CalendarClock size={16} /> Scheduled
          </button>
        )}
        <label className="search">
          <Search size={14} />
          <input
            type="search"
            placeholder="Find a session"
            aria-label="Find a session"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
        </label>
      </div>
      <div className="session-list">
        {groups.map(({ key, title, project, folder, sessions }, index) => (
          <section key={key}>
            <Heading title={title} project={project} folder={folder}>
              {index === 0 && <ListOptions />}
            </Heading>
            {sessions.map((session) => (
              <Row key={session.session_id} session={session} />
            ))}
            {sessions.length === 0 && <p className="group-empty">No sessions yet</p>}
          </section>
        ))}
        {groups.length === 0 && (
          <div className="no-sessions">
            {wanted ? "No session matches." : showArchived ? "Nothing is archived." : "Your sessions appear here."}
            <ListOptions />
          </div>
        )}
      </div>
      <div className="sidebar-bottom">
        <img src="/icon.svg" alt="" width={22} height={22} />
        <strong>{computer ?? "Pony"}</strong>
        {isPhone && <span className={`dot ${connection === "ready" ? "on" : ""}`} role="img" aria-label={connection === "ready" ? "Connected" : "Not connected"} />}
        <IconButton label="Settings" keys="Ctrl+," active={settingsOpen} onClick={() => (settingsOpen ? closeSettings() : openSettings())}>
          <Settings size={16} />
        </IconButton>
        {!isPhone && <Menu
          up
          end
          label="Theme and notifications"
          className="icon"
          button={theme === "dark" ? <Moon size={16} /> : theme === "light" ? <Sun size={16} /> : <Monitor size={16} />}
          items={[
            { heading: "Theme" },
            ...themes.map(([value, label, Icon]) => ({
              label,
              icon: <Icon size={15} />,
              checked: theme === value,
              onPick: () => useStore.setState({ theme: value }),
            })),
            "line",
            {
              label: notify ? "Turn notifications off" : "Turn notifications on",
              icon: notify ? <BellOff size={15} /> : <Bell size={15} />,
              onPick: () => useStore.setState({ notify: !notify }),
            },
          ]}
        />}
      </div>
    </nav>
  );
}

/** The name of a project or of a folder, and what can be done with it. */
function Heading({ title, project, folder, children }: { title: string; project?: Project; folder?: string; children: ReactNode }) {
  const isOpen = useStore((state) => !!project && state.projectPage === project.id);
  const start = () => {
    openSession(null);
    if (project) chooseProject(project.id);
    else if (folder) chooseFolder(folder);
  };
  const items: MenuItem[] = [];
  if (project) items.push({ label: "Open the project", icon: <FolderKanban size={15} />, onPick: () => openProjects(project.id) });
  if (project && !isPhone) items.push("line", { label: "Delete the project", icon: <Trash2 size={15} />, danger: true, onPick: () => useStore.setState({ deleting: project.id }) });
  if (folder && !isPhone) items.push({ label: "Make a project of this folder", icon: <FolderKanban size={15} />, onPick: () => openProjects("new", null, folder) });
  return (
    <div className="group-heading" onContextMenu={(event) => items.length > 0 && showMenu(event, items)}>
      {project ? (
        <h2>
          <button type="button" className={isOpen ? "active" : ""} title={`Instructions, files and settings of ${title}`} onClick={() => openProjects(project.id)}>
            <FolderKanban size={14} /> <span className="cut">{title}</span>
          </button>
        </h2>
      ) : (
        <h2 title={folder}>{title}</h2>
      )}
      {!isPhone && items.length > 0 && <Menu end label={`More for ${title}`} className="icon on-hover" button={<Ellipsis size={14} />} items={items} />}
      {(project || folder) && (
        <IconButton label={`New session in ${title}`} className="on-hover" onClick={start}>
          <Plus size={14} />
        </IconButton>
      )}
      {children}
    </div>
  );
}

function ListOptions() {
  const { grouping, showArchived } = useStore();
  const group = (value: "project" | "state" | "none", label: string) => ({
    label,
    checked: grouping === value,
    onPick: () => useStore.setState({ grouping: value }),
  });
  return (
    <Menu
      end
      label="Group and filter"
      className="icon"
      button={<ListFilter size={14} />}
      items={[
        { heading: "Group by" },
        group("project", "Project"),
        group("state", "State"),
        group("none", "Nothing"),
        "line",
        {
          label: showArchived ? "Show current sessions" : "Show archived sessions",
          icon: <Archive size={15} />,
          onPick: () => useStore.setState({ showArchived: !showArchived }),
        },
      ]}
    />
  );
}

function Row({ session }: { session: SessionInfo }) {
  const id = session.session_id;
  const isOpen = useStore((state) => state.active === id);
  const agent = useStore((state) => (state.active === id ? state.agent : null));
  const live = useStore((state) => state.views[id]?.agents);
  const agents = live?.length ? live : session.agents;
  // The others are still in the list of tasks, and in the chat where they were started.
  const shown = agents.filter(({ state }) => isActive(state));
  const active = isOpen && !shown.some((one) => one.id === agent);
  const unread = useStore((state) => !!state.unread[id]);
  const name = useStore((state) => state.views[id]?.name);
  const title = name ?? sessionTitle(session);
  const state = session.state === "idle" && unread ? "unread" : session.state;
  const label = { needs_you: "Needs you", working: "Working", unread: "Done", idle: "" }[state];
  const row = (
    <div className={`session ${active ? "active" : ""}`} onContextMenu={(event) => showMenu(event, sessionMenu(session))}>
      <button type="button" className="session-open" aria-current={active} onClick={() => openSession(id)}>
        <span className={`dot ${state}`} role="img" aria-label={label || "Idle"} title={label} />
        <span className="session-title">{title}</span>
        <span className="session-age">{state === "needs_you" ? "Needs you" : age(session.updated_ms)}</span>
      </button>
      <Menu
        end
        label={`More for ${title}`}
        className="icon on-hover"
        button={<Ellipsis size={15} />}
        items={sessionMenu(session)}
      />
    </div>
  );
  if (shown.length === 0) return row;
  return (
    <>
      {row}
      <ul className="session-agents" aria-label={`Agents of ${title}`}>
        {shown.map((one) => (
          <li key={one.id} className={`session ${one.id === agent ? "active" : ""}`}>
            <button
              type="button"
              className="session-open"
              title={one.task}
              aria-current={one.id === agent}
              onClick={() => {
                if (!isOpen) openSession(id);
                openAgent(one.id);
              }}
            >
              <span className={`dot ${one.state}`} />
              <span className="session-title">{one.name}</span>
              <span className="agent-state">{one.state}</span>
            </button>
            <IconButton label={`Stop ${one.name}`} onClick={() => stopAgent(id, one.name)}>
              <CircleStop size={15} />
            </IconButton>
          </li>
        ))}
      </ul>
    </>
  );
}

export function sessionMenu(session: SessionInfo) {
  const id = session.session_id;
  return [
    {
      label: "Rename",
      icon: <Pencil size={15} />,
      onPick: () => {
        const { active, agent } = useStore.getState();
        if (active !== id || agent) openSession(id);
        useStore.setState({ naming: true });
      },
    },
    { label: "Continue in a copy", icon: <Copy size={15} />, onPick: () => void branch(id) },
    ...(isPhone
      ? []
      : [
          { label: "Move to a project", icon: <FolderInput size={15} />, onPick: () => useStore.setState({ moving: [id] }) },
          {
            label: "Show the folder",
            icon: <FolderOpen size={15} />,
            onPick: () => void attempt(() => call("app/reveal", { cwd: placeOf(session), path: "" })),
          },
        ]),
    {
      label: session.archived ? "Take out of the archive" : "Archive",
      icon: session.archived ? <ArchiveRestore size={15} /> : <Archive size={15} />,
      onPick: () => void archive(id, !session.archived),
    },
  ];
}
