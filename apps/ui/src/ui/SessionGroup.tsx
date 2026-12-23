// A project or a state in the list, with its sessions.
import { ChevronRight, Ellipsis, FolderKanban, Plus, Trash2 } from "lucide-react";
import { type ReactNode, useState } from "react";
import type { Project, SessionInfo } from "../api";
import { isPhone } from "../platform";
import { latestAnd } from "../projects";
import { openProjects } from "../projectStore";
import { chooseProject, openSession, useStore } from "../store";
import { showMenu } from "./ContextMenu";
import { IconButton, Menu, type MenuItem } from "./parts";
import { SessionRow } from "./SessionRow";

/** How many sessions of a project are shown at first. */
const SHOWN = 5;

export interface ShownGroup {
  key: string;
  title: string;
  project?: Project;
  sessions: SessionInfo[];
}

/** With `whole`, all sessions are in view, such as those that a search found. */
export function SessionGroup({ group: { key, title, project, sessions }, whole }: { group: ShownGroup; whole: boolean }) {
  const { active, unread, folded } = useStore();
  const [all, setAll] = useState(false);
  const isOpen = whole || !folded.includes(key);
  const isNeeded = (session: SessionInfo) => session.state !== "idle" || session.session_id === active || !!unread[session.session_id];
  const shown = whole || all ? sessions : latestAnd(sessions, SHOWN, isNeeded);
  const fold = () => useStore.setState({ folded: isOpen ? [...folded, key] : folded.filter((one) => one !== key) });
  return (
    <section className={project ? "of-project" : ""}>
      <Heading title={title} project={project} isOpen={isOpen} onFold={whole ? undefined : fold}>
        {!isOpen && <Inside sessions={sessions} unread={unread} />}
      </Heading>
      {isOpen && shown.map((session) => <SessionRow key={session.session_id} session={session} />)}
      {isOpen && sessions.length === 0 && <p className="group-empty">No sessions yet</p>}
      {isOpen && !whole && (all ? sessions.length > SHOWN : shown.length < sessions.length) && (
        <button type="button" className="group-more" onClick={() => setAll(!all)}>
          {all ? "Show fewer" : `Show ${sessions.length - shown.length} more`}
        </button>
      )}
    </section>
  );
}

/** What a folded group hides: how many sessions, and whether one of them wants something. */
function Inside({ sessions, unread }: { sessions: SessionInfo[]; unread: Record<string, true> }) {
  const has = (state: SessionInfo["state"]) => sessions.some((session) => session.state === state);
  const [state, label] = has("needs_you")
    ? ["needs_you", "Needs you"]
    : has("working")
      ? ["working", "Working"]
      : sessions.some(({ session_id }) => unread[session_id])
        ? ["unread", "Done"]
        : [];
  return (
    <span className="group-inside">
      {state && <span className={`dot ${state}`} role="img" aria-label={label} title={label} />}
      {sessions.length}
    </span>
  );
}

/** The name of a group, and what can be done with it if it is a project. */
function Heading({ title, project, isOpen, onFold, children }: { title: string; project?: Project; isOpen: boolean; onFold?: () => void; children: ReactNode }) {
  const isShown = useStore((state) => !!project && state.projectPage === project.id);
  const items: MenuItem[] = [];
  if (project) items.push({ label: "Open the project", icon: <FolderKanban size={15} />, onPick: () => openProjects(project.id) });
  if (project && !isPhone) items.push("line", { label: "Delete the project", icon: <Trash2 size={15} />, danger: true, onPick: () => useStore.setState({ deleting: project.id }) });
  return (
    <div className="group-heading" onContextMenu={(event) => items.length > 0 && showMenu(event, items)}>
      {onFold && (
        <button type="button" className="fold" aria-expanded={isOpen} aria-label={`Sessions of ${title}`} title={isOpen ? "Fold" : "Unfold"} onClick={onFold}>
          <ChevronRight size={14} />
        </button>
      )}
      {project ? (
        <h2>
          <button type="button" className={isShown ? "active" : ""} title={`${project.cwd}\nOpen its instructions, files and settings`} onClick={() => openProjects(project.id)}>
            <FolderKanban size={14} /> <span className="cut">{title}</span>
          </button>
        </h2>
      ) : (
        <h2>
          <span className="cut">{title}</span>
        </h2>
      )}
      {children}
      {!isPhone && items.length > 0 && <Menu end label={`More for ${title}`} className="icon on-hover" button={<Ellipsis size={14} />} items={items} />}
      {project && (
        <IconButton
          label={`New session in ${title}`}
          className="on-hover"
          onClick={() => {
            openSession(null);
            chooseProject(project.id);
          }}
        >
          <Plus size={14} />
        </IconButton>
      )}
    </div>
  );
}
