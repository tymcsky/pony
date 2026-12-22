import { Check, Circle, CircleDot, GitBranch, GitCommitHorizontal, Square } from "lucide-react";
import type { SessionInfo } from "../api";
import type { SessionView } from "../session";
import { openAgent, send, slashCommands, useStore } from "../store";
import { LineCounts } from "./Diff";
import { folderName, IconButton, Meter, shortNumber } from "./parts";

/** Cards beside the chat: where the session runs, what it changed and what it is doing. */
export function Rail({ session, view }: { session: SessionInfo; view: SessionView }) {
  const id = session.session_id;
  const changes = useStore((state) => state.changes[session.cwd]);
  const project = useStore((state) => state.projects[session.cwd]);
  const agents = view.agents.length > 0 ? view.agents : session.agents;
  const added = changes?.files.reduce((sum, file) => sum + file.added, 0) ?? 0;
  const removed = changes?.files.reduce((sum, file) => sum + file.removed, 0) ?? 0;
  const count = (changes?.files.length ?? 0) + (changes?.omitted ?? 0);
  const used = view.contextUsed || session.context_tokens;
  const limit = session.context_limit;
  const showChanges = () => useStore.setState({ pane: "changes" });
  return (
    <aside className="rail" aria-label="Session details">
      <section>
        <h2>Environment</h2>
        <dl>
          <dt>Folder</dt>
          <dd title={session.cwd}>{folderName(session.cwd)}</dd>
          {changes?.branch && (
            <>
              <dt>Branch</dt>
              <dd title={changes.branch}>
                <GitBranch size={13} /> {changes.branch}
              </dd>
            </>
          )}
          <dt>Runs</dt>
          <dd>On this computer</dd>
          {project && (
            <>
              <dt>Sandbox</dt>
              <dd className={project.sandboxed ? "" : "warn"}>{project.sandboxed ? "On" : "Off"}</dd>
            </>
          )}
        </dl>
        {project?.warnings.map((warning) => (
          <p className="warn" key={warning}>
            {warning}
          </p>
        ))}
      </section>
      <section>
        <h2>Changes</h2>
        {!changes?.repository ? (
          <p>{changes ? "This folder has no Git repository." : "Looking for changes"}</p>
        ) : count === 0 ? (
          <p>Everything is committed.</p>
        ) : (
          <>
            <button type="button" className="rail-row" onClick={showChanges}>
              {count === 1 ? "1 file" : `${count} files`} <LineCounts added={added} removed={removed} />
            </button>
            <button
              type="button"
              className="rail-action"
              disabled={view.workingSince !== null}
              onClick={() => slashCommands(id).find(({ name }) => name === "commit")?.run("")}
            >
              <GitCommitHorizontal size={14} /> Commit
            </button>
          </>
        )}
      </section>
      <section>
        <h2>Context</h2>
        <div className="context-use">
          {limit ? <Meter share={used / limit} /> : null}
          <span>
            {shortNumber(used)}
            {limit ? ` of ${shortNumber(limit)}` : ""} tokens
          </span>
        </div>
        {view.costUsd > 0 && (
          <p>
            ${view.costUsd.toFixed(2)} so far{view.costKnown ? "" : ", without models of unknown price"}
          </p>
        )}
        <button
          type="button"
          className="rail-action"
          disabled={view.workingSince !== null || view.entries.length === 0}
          onClick={() => void send(id, { type: "compact" })}
        >
          Summarize to make room
        </button>
      </section>
      {view.tasks.length > 0 && (
        <section>
          <h2>Tasks</h2>
          <ul className="tasks">
            {view.tasks.map((task, index) => (
              <li key={index} className={task.status}>
                {task.status === "done" ? <Check size={14} /> : task.status === "in_progress" ? <CircleDot size={14} /> : <Circle size={14} />}
                <span>{task.title}</span>
              </li>
            ))}
          </ul>
        </section>
      )}
      {agents.length > 0 && (
        <section>
          <h2>Agents</h2>
          <ul className="agents">
            {agents.map((agent) => (
              <li key={agent.name}>
                <span className={`dot ${agent.state === "working" ? "working" : agent.state}`} />
                <button type="button" className="agent" title={`Open the conversation of ${agent.name}`} onClick={() => openAgent(agent.id)}>
                  <strong>{agent.name}</strong> <em>{agent.state}</em>
                  <p>{(agent.state === "working" && view.agentActivity[agent.name]) || agent.task}</p>
                </button>
                {["working", "waiting"].includes(agent.state) && (
                  <IconButton label={`Stop ${agent.name}`} onClick={() => void send(id, { type: "stop_agent", name: agent.name })}>
                    <Square size={12} />
                  </IconButton>
                )}
              </li>
            ))}
          </ul>
        </section>
      )}
      {session.background.some(({ end }) => end == null) && (
        <section>
          <h2>In the background</h2>
          <ul className="agents">
            {session.background
              .filter(({ end }) => end == null)
              .map((command) => (
                <li key={command.id}>
                  <span className="dot working" />
                  <code>{command.title}</code>
                </li>
              ))}
          </ul>
        </section>
      )}
    </aside>
  );
}
