import { Archive, ArchiveRestore, CircleStop, Copy, Ellipsis, FolderInput, FolderOpen, Pencil } from "lucide-react";
import type { SessionInfo } from "../api";
import { isPhone } from "../platform";
import { isActive } from "../session";
import { archive, attempt, branch, call, openAgent, openSession, placeOf, sessionTitle, stopAgent, useStore } from "../store";
import { showMenu } from "./ContextMenu";
import { age, IconButton, Menu } from "./parts";

/** A session in the list, with the agents that work for it. */
export function SessionRow({ session }: { session: SessionInfo }) {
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

/** What can be done with a session, for its button and for a right click. */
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
