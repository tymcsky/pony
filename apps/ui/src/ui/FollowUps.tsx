import { useState } from "react";
import type { FollowUp } from "../api";
import { startedFor, wasSent } from "../session";
import { openSession, sendTo, startFollowUp, useStore } from "../store";

/** Other work that Pony came across. It can go on here, or in a session of its own. */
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
  const sent = useStore(({ views }) => !!views[session] && wasSent(task, views[session]));
  const run = async (work: () => Promise<unknown>) => {
    setStarting(true);
    await work();
    setStarting(false);
  };
  return (
    <li>
      <strong>{task.title}</strong>
      {/* Pony takes this as the user's words, so they have to see all of it. */}
      <p>{task.prompt}</p>
      {started ? (
        <button type="button" onClick={() => openSession(started)}>
          Open its session
        </button>
      ) : sent ? (
        <small>Sent to Pony</small>
      ) : (
        <div>
          <button type="button" disabled={starting} title="Sends this to Pony in this session" onClick={() => void run(() => sendTo(session, task.prompt))}>
            Do it here
          </button>
          <button
            type="button"
            className="quiet"
            disabled={starting}
            title="Starts a session of its own. This one stays open"
            onClick={() => void run(() => startFollowUp(session, task))}
          >
            New session
          </button>
        </div>
      )}
    </li>
  );
}
