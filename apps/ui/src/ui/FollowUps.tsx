import { useState } from "react";
import type { FollowUp } from "../api";
import { startedFor } from "../session";
import { openSession, startFollowUp, useStore } from "../store";

/** Other work that Pony came across. Each can start in a session of its own. */
export function FollowUps({ session, tasks }: { session: string; tasks: FollowUp[] }) {
  return (
    <section className="follow-ups" aria-label="Follow-up work">
      <h3>Pony also came across this</h3>
      <ul>
        {tasks.map((task) => (
          <Task key={task.title} session={session} task={task} />
        ))}
      </ul>
    </section>
  );
}

function Task({ session, task }: { session: string; task: FollowUp }) {
  const [starting, setStarting] = useState(false);
  const started = useStore(({ sessions }) => {
    const cwd = sessions[session]?.cwd;
    return cwd && startedFor(task, cwd, Object.values(sessions))?.session_id;
  });
  const start = async () => {
    setStarting(true);
    await startFollowUp(session, task);
    setStarting(false);
  };
  return (
    <li>
      <div>
        <strong>{task.title}</strong>
        {/* The new session takes this as the user's words, so they have to see all of it. */}
        <p>{task.prompt}</p>
      </div>
      {started ? (
        <button type="button" onClick={() => openSession(started)}>
          Open
        </button>
      ) : (
        <button type="button" disabled={starting} title="Starts a session of its own. This one stays open" onClick={() => void start()}>
          Start
        </button>
      )}
    </li>
  );
}
