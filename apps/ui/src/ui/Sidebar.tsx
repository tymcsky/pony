import {
  Archive,
  Bell,
  BellOff,
  CalendarClock,
  FolderKanban,
  ListFilter,
  Monitor,
  Moon,
  Plus,
  Search,
  Settings,
  Sun,
} from "lucide-react";
import { useEffect, useState } from "react";
import type { SessionInfo } from "../api";
import { isPhone } from "../platform";
import { groupByProject, projectOf } from "../projects";
import { openProjects } from "../projectStore";
import { closeSettings, openSession, openSettings, sessionTitle, type Theme, useStore } from "../store";
import { folderName, IconButton, Menu } from "./parts";
import { SessionGroup, type ShownGroup } from "./SessionGroup";

const STATES = { needs_you: "Needs you", working: "Working", idle: "Idle" } as const;

function byState(sessions: SessionInfo[]): ShownGroup[] {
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
  const groups: ShownGroup[] =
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
        <div className="sidebar-find">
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
          <ListOptions />
        </div>
      </div>
      <div className="session-list">
        {groups.map((group) => (
          <SessionGroup key={group.key} group={group} whole={!!wanted || grouping !== "project"} />
        ))}
        {groups.length === 0 && (
          <div className="no-sessions">
            {wanted ? "No session matches." : showArchived ? "Nothing is archived." : "Your sessions appear here."}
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
