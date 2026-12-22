// What goes on in a session: Pony's own list of steps, its agents, and commands in the background.
import { Check, Circle, CircleDot, CircleStop } from "lucide-react";
import type { AgentInfo, BackgroundCommand, SessionInfo } from "../api";
import { doer, emptyView, isActive, running, type SessionView, type Task } from "../session";
import { openAgent, send, stopAgent, useStore } from "../store";
import { IconButton } from "./parts";

const NO_AGENTS: AgentInfo[] = [];

export const agentsOf = (session?: SessionInfo, view?: SessionView): AgentInfo[] =>
  view?.agents.length ? view.agents : (session?.agents ?? NO_AGENTS);

export function TaskList({ tasks, agents }: { tasks: Task[]; agents: AgentInfo[] }) {
  return (
    <ul className="tasks">
      {tasks.map((task, index) => {
        const name = doer(task, agents);
        const agent = agents.find((one) => one.name === name);
        return (
          <li key={index} className={task.status}>
            {task.status === "done" ? <Check size={14} /> : task.status === "in_progress" ? <CircleDot size={14} /> : <Circle size={14} />}
            <span>
              {task.title}
              {agent ? (
                <button type="button" className="doer" title={`Open the conversation of ${agent.name}`} onClick={() => openAgent(agent.id)}>
                  <span className={`dot ${agent.state}`} /> {agent.name}
                </button>
              ) : (
                name !== undefined && <span className="doer">{name ?? "Pony itself"}</span>
              )}
            </span>
          </li>
        );
      })}
    </ul>
  );
}

export function AgentList({ session, view, agents }: { session: string; view: SessionView; agents: AgentInfo[] }) {
  return (
    <ul className="agents">
      {agents.map((agent) => (
        <li key={agent.id}>
          <span className={`dot ${agent.state}`} />
          <button type="button" className="agent" title={`Open the conversation of ${agent.name}`} onClick={() => openAgent(agent.id)}>
            <strong>{agent.name}</strong> <em>{agent.model ? `${agent.state}, on ${agent.model}` : agent.state}</em>
            <p>{(agent.state === "working" && view.agentActivity[agent.name]) || agent.task}</p>
          </button>
          {isActive(agent.state) && (
            <IconButton label={`Stop ${agent.name}`} onClick={() => stopAgent(session, agent.name)}>
              <CircleStop size={15} />
            </IconButton>
          )}
        </li>
      ))}
    </ul>
  );
}

export function CommandList({ session, commands }: { session: string; commands: BackgroundCommand[] }) {
  return (
    <ul className="agents">
      {commands.map(({ id, title, end }) => (
        <li key={id}>
          <span className={`dot ${end == null ? "working" : ""}`} />
          <div>
            <code title={title}>{title}</code>
            {end != null && <p>{end}</p>}
          </div>
          {end == null && (
            <IconButton label={`Stop ${title}`} onClick={() => void send(session, { type: "stop_background", id })}>
              <CircleStop size={15} />
            </IconButton>
          )}
        </li>
      ))}
    </ul>
  );
}

/** Everything of the session in one place. `/tasks` opens it. */
export function TasksPane() {
  const session = useStore((state) => (state.active ? state.sessions[state.active] : undefined));
  const view = useStore((state) => (state.active ? state.views[state.active] : undefined)) ?? emptyView;
  const agents = agentsOf(session, view);
  const background = session?.background ?? [];
  const now = running(agents, background);
  const done = view.tasks.filter(({ status }) => status === "done").length;
  const id = session?.session_id ?? "";
  return (
    <div className="pane-body activity">
      <section>
        <h2>
          Agents {agents.length > 0 && <small>{now.agents.length > 0 ? `${now.agents.length} at work` : "none at work"}</small>}
        </h2>
        {agents.length > 0 ? (
          <AgentList session={id} view={view} agents={agents} />
        ) : (
          <p>{session ? "Pony has not started any in this session. It does all the work itself." : "Agents that Pony starts appear here."}</p>
        )}
      </section>
      <section>
        <h2>Commands in the background</h2>
        {background.length > 0 ? <CommandList session={id} commands={background} /> : <p>None are running.</p>}
      </section>
      <section>
        <h2>
          Pony's steps {view.tasks.length > 0 && <small>{`${done} of ${view.tasks.length} done`}</small>}
        </h2>
        {view.tasks.length > 0 ? <TaskList tasks={view.tasks} agents={agents} /> : <p>For longer work, Pony lists its steps here.</p>}
      </section>
    </div>
  );
}

/** Above the prompt box, so that nobody has to look for the agents that work. */
export function RunningBar({ session, view }: { session: SessionInfo; view: SessionView }) {
  const { agents, commands } = running(agentsOf(session, view), session.background);
  if (agents.length + commands.length === 0) return null;
  const parts = [];
  if (agents.length > 0) parts.push(agents.length === 1 ? "1 agent at work" : `${agents.length} agents at work`);
  if (commands.length > 0) parts.push(commands.length === 1 ? "1 command in the background" : `${commands.length} commands in the background`);
  return (
    <div className="running-bar">
      <button type="button" className="quiet" title="Show all of them (Ctrl+Shift+A)" onClick={() => useStore.setState({ pane: "tasks" })}>
        <span className="dot working" /> {parts.join(", ")}
      </button>
      {agents.slice(0, 4).map((agent) => (
        <button type="button" key={agent.id} title={view.agentActivity[agent.name] || agent.task} onClick={() => openAgent(agent.id)}>
          {agent.name}
        </button>
      ))}
    </div>
  );
}
