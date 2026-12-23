// A project, a folder or a state in the list, with its sessions.
import { ChevronRight, Ellipsis, Folder, FolderKanban, Plus, Trash2 } from "lucide-react";
import { type ReactNode, useState } from "react";
import type { Project, SessionInfo } from "../api";
import { isPhone } from "../platform";
import { latestAnd } from "../projects";
import { openProjects } from "../projectStore";
import { chooseFolder, chooseProject, openSession, useStore } from "../store";
import { showMenu } from "./ContextMenu";
import { IconButton, Menu, type MenuItem } from "./parts";
import { SessionRow } from "./SessionRow";

/** How many sessions of a project or folder are shown at first. */
const SHOWN = 5;

export interface ShownGroup {
  key: string;
  title: string;
  project?: Project;
  folder?: string;
  sessions: SessionInfo[];
}

/** With `whole`, all sessions are in view, such as those that a search found. */
export function SessionGroup({ group: { key, title, project, folder, sessions }, whole }: { group: ShownGroup; whole: boolean }) {
  const { active, unread, folded } = useStore();
  const [all, setAll] = useState(false);
  const isOpen = whole || !folded.includes(key);
  const isNeeded = (session: SessionInfo) => session.state !== "idle" || session.session_id === active || !!unread[session.session_id];
  const shown = whole || all ? sessions : latestAnd(sessions, SHOWN, isNeeded);
  const fold = () => useStore.setState({ folded: isOpen ? [...folded, key] : folded.filter((one) => one !== key) });
  return (
    <section className={project || folder ? "of-project" : ""}>
      <Heading title={title} project={project} folder={folder} isOpen={isOpen} onFold={whole ? undefined : fold}>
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

/** The name of a project or of a folder, and what can be done with it. */
function Heading({ title, project, folder, isOpen, onFold, children }: { title: string; project?: Project; folder?: string; isOpen: boolean; onFold?: () => void; children: ReactNode }) {
  const isShown = useStore((state) => !!project && state.projectPage === project.id);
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
      {onFold && (
        <button type="button" className="fold" aria-expanded={isOpen} aria-label={`Sessions of ${title}`} title={isOpen ? "Fold" : "Unfold"} onClick={onFold}>
          <ChevronRight size={14} />
        </button>
      )}
      {project ? (
        <h2>
          <button type="button" className={isShown ? "active" : ""} title={`Instructions, files and settings of ${title}`} onClick={() => openProjects(project.id)}>
            <FolderKanban size={14} /> <span className="cut">{title}</span>
          </button>
        </h2>
      ) : (
        <h2 title={folder}>
          {folder && <Folder size={14} />} <span className="cut">{title}</span>
        </h2>
      )}
      {children}
      {!isPhone && items.length > 0 && <Menu end label={`More for ${title}`} className="icon on-hover" button={<Ellipsis size={14} />} items={items} />}
      {(project || folder) && (
        <IconButton label={`New session in ${title}`} className="on-hover" onClick={start}>
          <Plus size={14} />
        </IconButton>
      )}
    </div>
  );
}
