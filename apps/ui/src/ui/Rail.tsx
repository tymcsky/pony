import { FolderInput, GitBranch, GitCommitHorizontal } from "lucide-react";
import { useEffect, useState } from "react";
import type { SessionInfo } from "../api";
import { latestReview, running, type SessionView } from "../session";
import { bringBack, call, openFile, openLatestReview, placeOf, send, slashCommands, useStore } from "../store";
import { AgentList, agentsOf, CommandList, TaskList } from "./Activity";
import { LineCounts } from "./Diff";
import { folderName, Meter, shortNumber } from "./parts";
import { Pull } from "./Pull";
import { leftText } from "./Review";

/** Cards beside the chat: where the session runs, what it changed and what it is doing. */
export function Rail({ session, view }: { session: SessionInfo; view: SessionView }) {
  const id = session.session_id;
  const place = placeOf(session);
  const changes = useStore((state) => state.changes[place]);
  const project = useStore((state) => state.projects[session.cwd]);
  const agents = agentsOf(session, view);
  const { commands } = running(agents, session.background);
  const [instructions, setInstructions] = useState<string | null>();
  useEffect(() => {
    call("workspace/list", { cwd: place, path: "" }).then(
      (entries) => setInstructions(["AGENTS.md", "CLAUDE.md"].find((name) => entries.some((entry) => entry.name === name)) ?? null),
      () => {},
    );
  }, [place, changes]);
  const added = changes?.files.reduce((sum, file) => sum + file.added, 0) ?? 0;
  const removed = changes?.files.reduce((sum, file) => sum + file.removed, 0) ?? 0;
  const count = (changes?.files.length ?? 0) + (changes?.omitted ?? 0);
  const used = view.contextUsed || session.context_tokens;
  const limit = session.context_limit;
  const findings = latestReview(view.entries)?.findings ?? [];
  const showChanges = () => useStore.setState({ pane: "changes" });
  return (
    <aside className="rail" aria-label="Session details">
      <section>
        <h2>Environment</h2>
        <dl>
          <dt>Folder</dt>
          <dd title={place}>
            {folderName(session.cwd)}
            {session.copy && ", a copy"}
          </dd>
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
          {instructions !== undefined && (
            <>
              <dt>Instructions</dt>
              <dd>
                {instructions ? (
                  <button type="button" className="link" data-file={instructions} onClick={() => void openFile(instructions)}>
                    {instructions}
                  </button>
                ) : (
                  <button
                    type="button"
                    className="link"
                    title="Pony looks at the project and writes an AGENTS.md"
                    disabled={view.workingSince !== null}
                    onClick={() => slashCommands(id).find(({ name }) => name === "init")?.run("")}
                  >
                    Let Pony write them
                  </button>
                )}
              </dd>
            </>
          )}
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
      {findings.length > 0 && (
        <section>
          <h2>Review</h2>
          <button type="button" className="rail-row" onClick={openLatestReview}>
            {findings.length === 1 ? "1 finding" : `${findings.length} findings`} <small>{leftText(findings)}</small>
          </button>
        </section>
      )}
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
        {session.copy && (
          <button
            type="button"
            className="rail-action"
            title="Until then, nothing that this session does changes the project (/merge)"
            disabled={view.workingSince !== null}
            onClick={() => bringBack(id)}
          >
            <FolderInput size={14} /> Bring into the project
          </button>
        )}
      </section>
      <Pull session={session} busy={view.workingSince !== null} hasChanges={count > 0} />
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
        <button type="button" className="rail-action" onClick={() => useStore.setState({ contextOpen: true })}>
          What fills it
        </button>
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
          <h2>Pony's steps</h2>
          <TaskList tasks={view.tasks} agents={agents} />
        </section>
      )}
      {agents.length > 0 && (
        <section>
          <h2>Agents</h2>
          <AgentList session={id} view={view} agents={agents} />
        </section>
      )}
      {commands.length > 0 && (
        <section>
          <h2>In the background</h2>
          <CommandList session={id} commands={commands} />
        </section>
      )}
    </aside>
  );
}
